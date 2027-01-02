//! Two computers with a database each, and a stand-in for the Hub between them: one asks the other,
//! which is the Main Machine of the board, to change it.

use jiff::SignedDuration;
use serde_json::{Value, json};

use super::super::changes;
use super::super::hub::tests::Computer;
use super::super::hub::{self as connection, check_in_with};
use super::super::shared_boards::tests::{git, main_machine};
use super::*;
use crate::config::TEST_HERDR_BIN;
use crate::domain::{
    Board, Difficulty, EntryVerdict, ItemEdit, ItemKind, NewItem, ReviewVerdict, ReworkBy,
    ReworkKind, Status, StopCause,
};
use crate::service::archive::{ArchiveAction, ArchiveResult, archive_items};
use crate::service::assign::update_item;
use crate::service::moves::{MoveOptions, block_item, move_one, report_completion, unblock_item};
use crate::service::rework::rework_item;
use crate::service::start::StartOptions;
use crate::store::{
    EntryVerdicts, FirstStep, ItemFilter, NewFinalize, NewReport, NewReview, NewRework, NextStep,
    ReorderTarget, SprintFilter,
};
use crate::test_dispatch::dispatched;
use crate::test_fake::write_fake;
use crate::test_hub::TestHub;

/// Somebody else has to carry out what arrives.
struct Keeps;

impl Handler for Keeps {
    fn knows(&self, kind: &str, format: u64) -> bool {
        Handlers.knows(kind, format)
    }

    fn handle(&self, it: &Incoming, handling: &Handling<'_>) -> Result<Outcome, StoreError> {
        Handlers.handle(it, handling)
    }
}

const ALLOWED: &str = "[machines.mini]\nmay_change = true\n";

pub(super) struct Pair {
    pub(super) hub: TestHub,
    pub(super) mac: Computer,
    pub(super) mini: Computer,
    pub(super) demo: Board,
    /// The settings of `mac`.
    pub(super) config: Config,
}

impl Pair {
    pub(super) fn new() -> Self {
        let hub = TestHub::start();
        let (mut mac, demo) = main_machine(&hub);
        fill(&mut mac.store, &demo);
        let invitation = connection::invite(&mut mac.store, "mini").expect("invite");
        let mut mini = Computer::new();
        connection::connect(&mut mini.store, &invitation.code).expect("connect");
        hub.join("demo", "mini");
        write_fake(mac.dir.path().join("herdr"), "#!/bin/sh\nexit 1\n");
        let mut pair = Self {
            hub,
            mac,
            mini,
            demo,
            config: toml::from_str(ALLOWED).expect("config"),
        };
        pair.step();
        pair
    }

    /// The step of `mac`, twice: what it does for a request has an answer, which it sends then.
    pub(super) fn step(&mut self) {
        let herdr = self.mac.dir.path().join("herdr");
        TEST_HERDR_BIN.set(herdr.to_string_lossy().into_owned());
        for _ in 0..2 {
            check_in_with(&mut self.mac.store, &self.config, &Handlers).expect("a step");
        }
    }

    /// Have `mini` send a request. Returns its id.
    pub(super) fn send(&mut self, payload: Value) -> String {
        let message = NewMessage {
            board: &self.hub.board("demo")[0],
            to: &self.hub.machine_id("mac"),
            kind: "change",
            payload,
            file: None,
        };
        let id = send(&mut self.mini.store, &message).expect("write");
        check_in_with(&mut self.mini.store, &Config::default(), &Handlers).expect("a step");
        id
    }

    pub(super) fn payload(&self, key: &str, action: &str, args: Value, seen: Value) -> Value {
        let until = Timestamp::now() + SignedDuration::from_secs(30);
        let mut payload = json!({
            "format": 1, "machine": "mini", "expires_at": until.to_string(),
            "action": action, "args": args, "seen": seen,
        });
        if !key.is_empty() {
            payload["key"] = json!(key);
        }
        payload
    }

    /// What `mac` has answered to the message with this id, with the kind.
    fn answer(&self, id: &str) -> Option<(String, Value)> {
        let messages = self.hub.messages().into_iter();
        let kinds = ["changed", "not_changed"];
        let mut answers = messages
            .filter(|it| kinds.contains(&&*it.kind) && it.contents()["message"] == json!(id));
        let answer = answers.next().map(|it| (it.kind.clone(), it.contents()));
        assert!(answers.next().is_none(), "answered twice");
        answer
    }

    fn ask(&mut self, key: &str, action: &str, args: Value, seen: Value) -> (String, Value) {
        let before = self.last_entry(key);
        let id = self.send(self.payload(key, action, args, seen));
        self.step();
        let (kind, answer) = self.answer(&id).expect("an answer");
        // The item is a new one if the request has no key.
        let about = answer["key"].as_str().unwrap_or_default();
        let is_numbered = kind == "changed" || (answer["code"] == "stale" && !key.is_empty());
        let known = before..=self.last_entry(about);
        let last = answer.get("last_entry").map(Value::as_i64);
        let is_right = last.map(|last| last.is_some_and(|last| known.contains(&last)));
        assert_eq!(is_right, is_numbered.then_some(true), "{known:?}: {answer}");
        (kind, answer)
    }

    /// That of the history of an item here. Without one, 0.
    fn last_entry(&self, key: &str) -> i64 {
        let last = self.mac.store.last_entry(self.demo.id, key);
        last.expect("read").unwrap_or_default()
    }

    /// The same when `mac` refuses. Returns the code and the reason.
    fn refused(&mut self, key: &str, action: &str, args: Value, seen: Value) -> (String, String) {
        let before = self.state();
        let (kind, answer) = self.ask(key, action, args, seen);
        assert_eq!(kind, "not_changed", "{answer}");
        assert_eq!(self.state(), before, "{action}");
        let text = |field: &str| answer[field].as_str().unwrap_or_default().to_string();
        (text("code"), text("reason"))
    }

    pub(super) fn state(&self) -> Vec<String> {
        state(&self.mac.store, &self.demo)
    }

    /// Who has asked for what is in the history of an item, without what nobody else has.
    fn asked_for(&self, key: &str) -> Vec<(String, String)> {
        let item = self.mac.store.get_item(self.demo.id, key).expect("read");
        let events = self.mac.store.events_for_item(item.expect("there").id);
        let events = events.expect("events").into_iter();
        let asked = events.filter_map(|event| Some((event.kind, event.from_machine?)));
        asked.collect()
    }

    fn seen_review(&self, key: &str) -> Value {
        let store = &self.mac.store;
        let item = store.get_item(self.demo.id, key).expect("read");
        let seen = store.seen_report(&item.expect("there")).expect("read");
        json!({ "status": seen.status, "since": seen.since, "reported_at": seen.reported_at })
    }
}

pub(super) fn new_item(title: &str) -> NewItem {
    NewItem {
        kind: ItemKind::Task,
        title: title.to_string(),
        description: None,
        acceptance: None,
        priority: 3,
        points: None,
        difficulty: None,
        labels: Vec::new(),
        external_ref: None,
        workspace_id: None,
        pane_id: None,
        tab_id: None,
        agent_name: None,
        due_on: None,
        estimate_minutes: None,
        spent_minutes: None,
        goal_item: false,
        machine: None,
    }
}

/// S-1 and S-2 are in the Backlog, S-3 is Ready, S-4 In Progress, S-5 Blocked, S-6 in Review with
/// a report, S-7 Done and S-8 archived. S-3 to S-7 are in the sprint, S-2 waits for S-1.
/// Items in every status, some of them in the sprint `m3`.
pub(in crate::service) fn fill(store: &mut Store, board: &Board) {
    let sprint = store
        .start_sprint(board.id, "m3", 14, None)
        .expect("sprint");
    for number in 1..=8 {
        let new = NewItem {
            points: Some(2),
            ..new_item(&format!("work {number}"))
        };
        let sprint = (3..=7).contains(&number).then_some(sprint.id);
        store.create_item(board.id, &new, sprint).expect("create");
    }
    let mut go = |key: &str, statuses: &[Status]| {
        for status in statuses {
            store.move_item(board.id, key, *status).expect("move");
        }
    };
    use Status::{Done, InProgress, Ready, Review};
    go("S-3", &[Ready]);
    go("S-4", &[Ready, InProgress]);
    go("S-5", &[Ready, InProgress]);
    go("S-6", &[Ready, InProgress]);
    go("S-7", &[Ready, InProgress, Review, Done]);
    let blocked = store.block_item(board.id, "S-5", Some("a key"), None);
    blocked.expect("block");
    let report = store.report_completion(board.id, "S-6", "done", None);
    report.expect("report");
    store.archive_item(board.id, "S-8").expect("archive");
    store.add_dependency(board.id, "S-2", "S-1").expect("wait");
}

/// All of a board but the times, and who has asked for it.
fn state(store: &Store, board: &Board) -> Vec<String> {
    let everything = ItemFilter {
        status: None,
        sprint: SprintFilter::All,
        include_archived: true,
    };
    let mut state = Vec::new();
    for item in store.list_items(board.id, everything).expect("items") {
        let edit = ItemEdit::of(&item);
        state.push(format!(
            "{} {} {:?} rank {} archived {} {edit:?}",
            item.key,
            item.status,
            item.sprint_id,
            item.rank,
            item.archived_at.is_some()
        ));
        let (blockers, _) = store
            .dependencies_for_item(board.id, &item.key)
            .expect("dependencies");
        for blocker in blockers {
            state.push(format!("{} waits for {}", item.key, blocker.key));
        }
        for event in store.events_for_item(item.id).expect("events") {
            let (from, to) = (event.from_status, event.to_status);
            let note = event.note;
            state.push(format!(
                "{} {} {from:?} {to:?} {note:?}",
                item.key, event.kind
            ));
        }
    }
    state.sort();
    state
}

/// The same board on a computer that nobody asks.
struct Here {
    _hub: TestHub,
    computer: Computer,
    board: Board,
    config: Config,
}

impl Here {
    fn new() -> Self {
        let hub = TestHub::start();
        let (mut computer, board) = main_machine(&hub);
        fill(&mut computer.store, &board);
        Self {
            _hub: hub,
            computer,
            board,
            config: Config::default(),
        }
    }

    fn move_to(&mut self, key: &str, to: Status) -> anyhow::Result<()> {
        let (store, options) = (&mut self.computer.store, MoveOptions::default());
        move_one(store, &self.board, &self.config, key, to, options).map(|_| ())
    }

    fn archive(&mut self, key: &str, action: ArchiveAction) -> anyhow::Result<()> {
        let (store, herdr) = (&mut self.computer.store, crate::herdr::Herdr::new());
        let keys = [key.to_string()];
        let outcome = archive_items(&herdr, store, &self.board, &keys, action, &self.config);
        match outcome.results.into_iter().next().expect("a result") {
            ArchiveResult::Failed { error, .. } => Err(error.into()),
            _ => Ok(()),
        }
    }

    /// Do what a human does on this computer for the same.
    fn act(&mut self, key: &str, action: &str, args: &Value) -> anyhow::Result<()> {
        let id = self.board.id;
        let text = |name: &str| args[name].as_str().map(str::to_string);
        let sprint = self.computer.store.current_sprint(id)?.map(|it| it.id);
        let (board, config) = (self.board.clone(), self.config.clone());
        let store = &mut self.computer.store;
        match action {
            "accept" => self.move_to(key, Status::Done)?,
            "move" => self.move_to(key, text("to").expect("to").parse().expect("a status"))?,
            "archive" => self.archive(key, ArchiveAction::Archive)?,
            "unarchive" => self.archive(key, ArchiveAction::Restore)?,
            "rework" => {
                let rework = NewRework {
                    by: ReworkBy::Human,
                    kind: Some(ReworkKind::Human),
                    agent_kind: None,
                    reason: &text("reason").expect("a reason"),
                    commit: None,
                    unmerged_base: None,
                };
                let options = StartOptions::from_config(&config, &board, None)?;
                rework_item(store, &board, &config, key, rework, &options, &mut |_| {})?;
            }
            "block" => {
                block_item(store, &board, &config, key, text("reason").as_deref(), None)?;
            }
            "unblock" => {
                unblock_item(store, &board, &config, key, text("reason").as_deref(), None)?;
            }
            "add_to_sprint" => {
                store.set_item_sprint(id, key, sprint)?;
            }
            "remove_from_sprint" => {
                store.set_item_sprint(id, key, None)?;
            }
            "rank" => {
                let target = match text("before") {
                    Some(other) => ReorderTarget::Before(other),
                    None => ReorderTarget::After(text("after").expect("a place")),
                };
                store.reorder_item(id, key, target)?;
            }
            "edit" => {
                let edit: ItemEdit = serde_json::from_value(args["fields"].clone())?;
                update_item(store, &board, &config, key, &edit, None)?;
            }
            "add_dependency" => store.add_dependency(id, key, &text("on").expect("on"))?,
            "remove_dependency" => store.remove_dependency(id, key, &text("on").expect("on"))?,
            other => panic!("{other}"),
        }
        Ok(())
    }
}

/// Write to a database without the rules of the store.
fn write(store: &Store, sql: &str) {
    let path = store.path().expect("a file");
    let database = rusqlite::Connection::open(path).expect("open");
    assert!(database.execute(sql, []).expect("write") > 0, "{sql}");
}

fn new_review(key: &str) -> NewReview<'_> {
    NewReview {
        auto_review: None,
        board_id: 1,
        key,
        reviewer_agent: "review-demo-s-6",
        agent_kind: "claude",
        instead_of: None,
        reviewer_pane: None,
        reviewer_workspace: None,
        reviewer_tab: None,
        token: "t",
        base_ref: None,
        head_ref: None,
        commit: None,
        settled: &[],
    }
}

fn seen(status: &str) -> Value {
    json!({ "status": status })
}

/// One after the other, each on what the others have left.
#[test]
fn every_action_has_the_same_result_as_on_this_computer_and_says_who_has_asked() {
    let (mut pair, mut here) = (Pair::new(), Here::new());
    let m3 = json!({ "sprint": "m3" });
    for (key, action, args, status, entry) in [
        (
            "S-4",
            "block",
            json!({ "reason": "a key" }),
            "blocked",
            "blocked",
        ),
        (
            "S-4",
            "unblock",
            json!({ "reason": "it is here" }),
            "in_progress",
            "unblocked",
        ),
        (
            "S-5",
            "unblock",
            json!({ "reason": null }),
            "in_progress",
            "unblocked",
        ),
        (
            "S-5",
            "block",
            json!({ "reason": null }),
            "blocked",
            "blocked",
        ),
        ("S-6", "accept", json!({}), "done", "moved"),
        (
            "S-1",
            "rank",
            json!({ "after": "S-2" }),
            "backlog",
            "ranked",
        ),
        (
            "S-1",
            "rank",
            json!({ "before": "S-2" }),
            "backlog",
            "ranked",
        ),
        (
            "S-2",
            "remove_dependency",
            json!({ "on": "S-1" }),
            "backlog",
            "dependency_removed",
        ),
        (
            "S-2",
            "add_dependency",
            json!({ "on": "S-3" }),
            "backlog",
            "dependency_added",
        ),
        (
            "S-1",
            "add_to_sprint",
            m3.clone(),
            "backlog",
            "added_to_sprint",
        ),
        (
            "S-1",
            "remove_from_sprint",
            m3,
            "backlog",
            "removed_from_sprint",
        ),
        ("S-1", "move", json!({ "to": "ready" }), "ready", "moved"),
        (
            "S-1",
            "move",
            json!({ "to": "backlog" }),
            "backlog",
            "moved",
        ),
        (
            "S-3",
            "move",
            json!({ "to": "in_progress" }),
            "in_progress",
            "moved",
        ),
        ("S-4", "move", json!({ "to": "review" }), "review", "moved"),
        (
            "S-3",
            "move",
            json!({ "to": "cancelled" }),
            "cancelled",
            "moved",
        ),
        ("S-7", "archive", json!({}), "done", "archived"),
        ("S-8", "unarchive", json!({}), "backlog", "unarchived"),
    ] {
        let item = pair.mac.store.get_item(pair.demo.id, key).expect("read");
        let seen = match action {
            "accept" => pair.seen_review(key),
            _ => seen(item.expect("there").status.as_str()),
        };
        here.act(key, action, &args).expect(action);
        let asked_before = pair.asked_for(key).len();
        let (kind, answer) = pair.ask(key, action, args, seen);
        assert_eq!(kind, "changed", "{answer}");
        let on_here = state(&here.computer.store, &here.board);
        assert_eq!(pair.state(), on_here, "{action}");
        let told = (&answer["key"], &answer["status"], &answer["next"]);
        assert_eq!(
            told,
            (&json!(key), &json!(status), &Value::Null),
            "{action}"
        );
        let by_mini = (entry.to_string(), "mini".to_string());
        assert_eq!(pair.asked_for(key)[asked_before..], [by_mini], "{action}");
        // A copy with that entry has the change.
        assert_eq!(answer["last_entry"], pair.last_entry(key), "{action}");
    }
}

#[test]
fn an_edit_changes_only_its_fields_and_a_new_item_is_as_if_made_here() {
    let (mut pair, mut here) = (Pair::new(), Here::new());
    let fields = json!({
        "title": "more work", "kind": "bug", "priority": 1, "points": null, "difficulty": "hard",
        "labels": ["api"], "external_ref": "gh:1", "due_on": "2027-01-31", "estimate_minutes": 60,
        "spent_minutes": 5, "description": "how\nand why", "acceptance": "- when",
    });
    let was = json!({
        "title": "work 4", "kind": "task", "priority": 3, "points": 2, "difficulty": null,
        "labels": [], "external_ref": null, "due_on": null, "estimate_minutes": null,
        "spent_minutes": null, "description": null, "acceptance": null,
    });
    let args = json!({ "fields": fields });
    here.act("S-4", "edit", &args).expect("edit");
    let (kind, answer) = pair.ask("S-4", "edit", args, was);
    assert_eq!(kind, "changed", "{answer}");
    assert_eq!(pair.state(), state(&here.computer.store, &here.board));
    assert_eq!(
        pair.asked_for("S-4"),
        [("edited".to_string(), "mini".to_string())]
    );
    assert_eq!(answer["last_entry"], pair.last_entry("S-4"));

    // This one has two entries.
    let args = json!({ "fields": { "machine": "mini" } });
    let (kind, answer) = pair.ask("S-1", "edit", args, json!({ "machine": null }));
    assert_eq!(kind, "changed");
    assert_eq!(answer["last_entry"], pair.last_entry("S-1"));
    let by_mini = ("machine_changed".to_string(), "mini".to_string());
    assert!(pair.asked_for("S-1").contains(&by_mini));

    let fields = json!({ "title": " say how often ", "priority": 2, "labels": ["web"] });
    let args = json!({ "sprint": "m3", "fields": fields });
    let (kind, answer) = pair.ask("", "create", args, json!({}));
    assert_eq!(
        (&*kind, &answer["key"]),
        ("changed", &json!("S-9")),
        "{answer}"
    );
    assert_eq!(answer["status"], "backlog");
    assert_eq!(answer["last_entry"], pair.last_entry("S-9"));
    let store = &pair.mac.store;
    let new = store
        .get_item(pair.demo.id, "S-9")
        .expect("read")
        .expect("new");
    assert_eq!(
        (&*new.title, new.kind, new.priority),
        ("say how often", ItemKind::Task, 2)
    );
    assert_eq!(new.labels, ["web"]);
    let sprint = store
        .current_sprint(pair.demo.id)
        .expect("read")
        .expect("one");
    assert_eq!(new.sprint_id, Some(sprint.id));
    assert!(
        pair.asked_for("S-9")
            .contains(&("created".to_string(), "mini".to_string()))
    );

    let args = json!({ "sprint": null, "fields": { "title": "later", "difficulty": "easy" } });
    let (_, answer) = pair.ask("", "create", args, json!({}));
    let new = pair.mac.store.get_item(pair.demo.id, "S-10").expect("read");
    let new = new.expect("new");
    assert_eq!(answer["key"], "S-10");
    assert_eq!((new.sprint_id, new.priority), (None, 3));
    assert_eq!(new.difficulty, Some(Difficulty::Easy));
}

/// The same sentence as on this computer, and the board stays as it is.
#[test]
fn what_the_rules_do_not_allow_is_refused_as_on_this_computer() {
    let (mut pair, mut here) = (Pair::new(), Here::new());
    for (key, action, args, status, expected) in [
        (
            "S-1",
            "move",
            json!({ "to": "review" }),
            "backlog",
            "cannot move",
        ),
        ("S-4", "accept", json!({}), "in_progress", "cannot move"),
        (
            "S-1",
            "block",
            json!({ "reason": null }),
            "backlog",
            "cannot move",
        ),
        (
            "S-4",
            "unblock",
            json!({ "reason": null }),
            "in_progress",
            "must be Blocked",
        ),
        (
            "S-4",
            "rework",
            json!({ "reason": "no" }),
            "in_progress",
            "only an item in Review",
        ),
        ("S-3", "rank", json!({ "after": "S-1" }), "ready", "S-1"),
        (
            "S-7",
            "remove_from_sprint",
            json!({ "sprint": "m3" }),
            "done",
            "a done item",
        ),
        (
            "S-1",
            "add_dependency",
            json!({ "on": "S-2" }),
            "backlog",
            "S-2",
        ),
        (
            "S-1",
            "add_dependency",
            json!({ "on": "S-1" }),
            "backlog",
            "S-1",
        ),
    ] {
        let seen = match action {
            "accept" | "rework" => pair.seen_review(key),
            _ => seen(status),
        };
        let error = here.act(key, action, &args).expect_err(action);
        let (code, reason) = pair.refused(key, action, args, seen);
        // The kind of error in front of it says nothing to a human.
        assert!(code == "refused" && !reason.is_empty());
        assert!(format!("{error:#}").ends_with(&reason), "{reason}");
        assert!(
            format!("{error:#}").contains(expected),
            "{action}: {error:#}"
        );
    }

    // It waits for S-1.
    for computer in [&mut pair.mac.store, &mut here.computer.store] {
        computer.move_item(1, "S-2", Status::Ready).expect("move");
    }
    let args = json!({ "to": "in_progress" });
    let error = here.act("S-2", "move", &args).expect_err("blocked");
    let (code, reason) = pair.refused("S-2", "move", args, seen("ready"));
    assert_eq!((&*code, &*reason), ("refused", "S-2 is blocked by S-1"));
    assert_eq!(reason, error.to_string());

    // What the other machine should not have let through.
    pair.hub.leave_unchecked("change");
    for (action, args, seen, expected) in [
        ("move", json!({ "to": "done" }), seen("backlog"), "accepted"),
        (
            "move",
            json!({ "to": "blocked" }),
            seen("backlog"),
            "blocked",
        ),
        (
            "rework",
            json!({ "reason": " " }),
            pair.seen_review("S-6"),
            "reason must not be empty",
        ),
        (
            "edit",
            json!({ "fields": { "title": " " } }),
            json!({ "title": "work 1" }),
            "title",
        ),
        (
            "edit",
            json!({ "fields": { "priority": 9 } }),
            json!({ "priority": 3 }),
            "priority",
        ),
        (
            "edit",
            json!({ "fields": { "due_on": "soon" } }),
            json!({ "due_on": null }),
            "soon",
        ),
    ] {
        let (code, reason) = pair.refused("S-1", action, args, seen);
        assert_eq!(code, "refused", "{action}: {reason}");
        assert!(reason.contains(expected), "{action}: {reason}");
    }
}

/// The Reviewer has said that an entry is not met. On this computer the checks would run once more
/// all the same, for which the other one does not have to wait.
#[test]
fn what_is_known_to_speak_against_an_item_is_refused_without_checks() {
    let mut pair = Pair::new();
    let ran = pair.mac.dir.path().join("ran");
    pair.config.dod = toml::from_str(&format!(
        "enforce = \"block\"\nitems = [{{ text = \"documented\" }}, {{ text = \"tests\", check = \"touch '{}'\" }}]",
        ran.display()
    ))
    .expect("settings");
    let (store, board) = (&mut pair.mac.store, pair.demo.id);
    let review = new_review("S-6");
    store.start_review(review).expect("start the review");
    let unmet = [EntryVerdict {
        text: "documented".to_string(),
        met: false,
        note: Some("no page names it".to_string()),
        checked_commit: None,
    }];
    let entries = EntryVerdicts {
        dod: &unmet,
        ..EntryVerdicts::default()
    };
    let verdict = ReviewVerdict::Rejected;
    store
        .finish_review(board, "S-6", verdict, None, "t", false, entries)
        .expect("finish the review");

    let seen = pair.seen_review("S-6");
    let (code, reason) = pair.refused("S-6", "accept", json!({}), seen);
    let expected = "S-6 does not meet the Definition of Done: documented";
    assert_eq!(code, "refused");
    assert!(reason.starts_with(expected), "{reason}");
    assert!(!ran.exists());
}

/// On this computer, both moves have a Reviewer start.
#[test]
fn what_another_machine_moves_to_review_gets_no_reviewer() {
    let (mut pair, mut here) = (Pair::new(), Here::new());
    for config in [&mut pair.config, &mut here.config] {
        config.review.auto = Some(true);
    }
    let item = |store: &Store, key: &str| {
        let item = store.get_item(1, key).expect("read");
        item.expect("there")
    };
    let review = |store: &Store, key: &str| {
        let review = store.current_auto_review(item(store, key).id);
        review.expect("read")
    };
    for (key, from) in [("S-4", "in_progress"), ("S-5", "blocked")] {
        here.move_to(key, Status::Review).expect("move");
        assert!(review(&here.computer.store, key).is_some(), "{key}");

        let (kind, answer) = pair.ask(key, "move", json!({ "to": "review" }), seen(from));
        assert_eq!((&*kind, &answer["status"]), ("changed", &json!("review")));
        let notes = answer["notes"].as_array().expect("a list");
        let note = notes.last().and_then(Value::as_str).expect("a note");
        assert!(
            note.starts_with("Automatic Review does not begin"),
            "{note}"
        );
        let store = &pair.mac.store;
        assert_eq!(item(store, key).status, Status::Review);
        assert!(review(store, key).is_none(), "{key}");
        // Nor does a sync find one that somebody has not got to begin.
        let due = store.due_reviews(1).expect("read");
        assert!(due.iter().all(|(due, _)| due != key), "{key}");
        let moved = ("moved".to_string(), "mini".to_string());
        assert_eq!(pair.asked_for(key), [moved]);
    }

    // What an agent reports is another matter: that did not come from another machine.
    let (store, config) = (&mut pair.mac.store, &pair.config);
    let (report, options) = (NewReport::from("done"), MoveOptions::default());
    report_completion(store, &pair.demo, config, "S-4", report, options, None).expect("report");
    assert!(review(store, "S-4").is_some());
}

#[test]
fn nobody_hears_that_an_acceptance_has_changed_nothing_if_it_has() {
    refused_after_taking_over("accept", json!({}));
}

#[test]
fn nobody_hears_that_a_return_has_changed_nothing_if_it_has() {
    refused_after_taking_over("rework", json!({ "reason": "no" }));
}

/// Whoever accepts or returns an item takes it over first, and may be refused after that.
fn refused_after_taking_over(action: &str, args: Value) {
    type Prepare = fn(&mut Store, &Board);
    let stopped_merge: Prepare = |store, board| {
        let merge = NewFinalize {
            queued: None,
            board_id: board.id,
            key: "S-6",
            agent: "finalize-demo-s-6",
            pane_id: None,
            workspace_id: None,
            tab_id: None,
            token: "t",
            base_ref: None,
            head_ref: None,
            worktree_path: None,
            source_checkout: None,
            auto_review: None,
            ahead: None,
        };
        let merge = store.start_finalize(merge).expect("start the merge");
        assert!(merge.is_pending());
        write(store, "UPDATE item_finalize SET stopped_at = requested_at");
    };
    let silent_reviewer: Prepare = |store, board| {
        let item = store.get_item(board.id, "S-6").expect("read");
        let asking = store.start_auto_review(item.expect("there").id, None, FirstStep::Asking);
        let asking = asking.expect("ask");
        let review = NewReview {
            auto_review: Some(asking.id),
            ..new_review("S-6")
        };
        store.start_review(review).expect("start the review");
        let gives_up = NextStep::Stopped {
            cause: StopCause::NoVerdict,
            note: None,
        };
        let stopped = store.step_auto_review(&asking, gives_up, false);
        assert!(stopped.expect("give up"));
    };
    let mut pair = Pair::new();
    pair.config.dod =
        toml::from_str("enforce = \"block\"\nitems = [{ text = \"tests\", check = \"true\" }]")
            .expect("settings");
    // It needs a worktree, which cannot be made here: this is no repository.
    let dir = pair.mac.dir.path().display().to_string();
    let store = &pair.mac.store;
    write(store, "UPDATE item SET always_worktree = 1");
    write(store, &format!("UPDATE board SET repo_root = '{dir}'"));

    let seen_review = pair.seen_review("S-6");
    // What speaks against it is known at once.
    let (code, reason) = pair.refused("S-6", action, args.clone(), seen_review.clone());
    assert_eq!(code, "refused", "{reason}");
    let mut failed = Vec::new();
    for (prepare, cancelled) in [
        (stopped_merge, "finalize_cancelled"),
        (silent_reviewer, "review_cancelled"),
    ] {
        prepare(&mut pair.mac.store, &pair.demo);
        let id = pair.send(pair.payload("S-6", action, args.clone(), seen_review.clone()));
        pair.step();
        assert_eq!(pair.answer(&id), None, "{cancelled}");

        // The board says what has happened.
        let item = pair.mac.store.get_item(pair.demo.id, "S-6").expect("read");
        let item = item.expect("there");
        assert_eq!(item.status, Status::Review);
        let events = pair.mac.store.events_for_item(item.id).expect("events");
        let [.., before, last] = &*events else {
            panic!("{events:?}");
        };
        assert_eq!((&*before.kind, &*last.kind), (cancelled, "change_failed"));
        assert!(before.from_machine.is_none() && last.note.is_some());
        failed.push(("change_failed".to_string(), "mini".to_string()));
        assert_eq!(pair.asked_for("S-6"), failed);
    }
    let (kind, _) = pair.ask("S-3", "archive", json!({}), seen("ready"));
    assert_eq!(kind, "changed");
}

/// It is In Progress by then, or waits for another machine, and nothing goes on here. An item whose
/// agent still has to get the reason is in Review.
#[test]
fn an_item_that_goes_back_to_another_machine_is_returned_at_once() {
    for (is_away, status) in [(false, "in_progress"), (true, "ready")] {
        let mut pair = Pair::new();
        let repo = pair.mac.dir.path().join("repo");
        std::fs::create_dir(&repo).expect("a directory");
        git(&repo, &["init", "-q"]);
        let store = &mut pair.mac.store;
        let repo = format!("UPDATE board SET repo_root = '{}'", repo.display());
        write(store, &repo);
        let database = rusqlite::Connection::open(store.path().expect("a file")).expect("open");
        dispatched(&database, "S-6", "mini");
        let report = store.report_completion(pair.demo.id, "S-6", "done there", None);
        report.expect("report");
        if is_away {
            let mini = pair.hub.machine_id("mini");
            let away = store.send_away(&mini, false, &[], "claude");
            away.expect("send it away");
        }

        let seen = pair.seen_review("S-6");
        let (kind, answer) = pair.ask("S-6", "rework", json!({ "reason": "no tests" }), seen);
        let told = (&*kind, &answer["status"], &answer["next"]);
        assert_eq!(told, ("changed", &json!(status), &Value::Null), "{answer}");
        let returned = ("rework_requested".to_string(), "mini".to_string());
        assert_eq!(pair.asked_for("S-6"), [returned]);
    }
}

/// Neither the one that is not known, nor what is known with something in it that is not, such as
/// a way around the rules.
#[test]
fn what_is_not_known_is_not_ignored() {
    let mut pair = Pair::new();
    pair.hub.leave_unchecked("change");
    let of_review = pair.seen_review("S-6");
    for (key, action, args, seen) in [
        ("S-6", "start", json!({}), seen("review")),
        ("S-6", "prompt", json!({ "text": "go on" }), seen("review")),
        ("S-6", "review", json!({}), seen("review")),
        ("S-6", "push", json!({}), seen("review")),
        ("S-6", "accept", json!({ "force": true }), of_review.clone()),
        (
            "S-6",
            "rework",
            json!({ "reason": "no", "agent": "codex" }),
            of_review.clone(),
        ),
        ("S-6", "accept", json!({}), seen("review")),
        (
            "S-1",
            "move",
            json!({ "to": "ready", "force": true }),
            seen("backlog"),
        ),
        ("S-1", "move", json!({ "to": "somewhere" }), seen("backlog")),
        (
            "S-1",
            "edit",
            json!({ "fields": { "parent": "S-2" } }),
            json!({ "parent": null }),
        ),
        ("S-1", "", Value::Null, Value::Null),
        ("", "archive", json!({}), seen("backlog")),
    ] {
        let (code, reason) = pair.refused(key, action, args, seen);
        assert_eq!(code, "not_supported", "{action}: {reason}");
        let version = env!("CARGO_PKG_VERSION");
        let who = format!("herdr-scrum {version} on mac does not know ");
        assert!(reason.starts_with(&who), "{reason}");
    }
    let expected = format!(
        "herdr-scrum {} on mac does not know the action \"transfer\"",
        env!("CARGO_PKG_VERSION")
    );
    let refused = pair.refused("S-1", "transfer", json!({}), json!({}));
    assert_eq!(refused, ("not_supported".to_string(), expected));
}

#[test]
fn an_item_or_a_board_that_is_gone_is_named() {
    let mut pair = Pair::new();
    for (key, action, args, missing) in [
        ("S-99", "archive", json!({}), "S-99"),
        ("S-1", "rank", json!({ "before": "S-98" }), "S-98"),
        ("S-1", "add_dependency", json!({ "on": "S-97" }), "S-97"),
        ("S-1", "remove_dependency", json!({ "on": "S-97" }), "S-97"),
    ] {
        let (code, reason) = pair.refused(key, action, args, seen("backlog"));
        let expected = format!("item not found: {missing}");
        assert_eq!((&*code, reason), ("no_item", expected), "{action}");
    }

    // It is not shared any more, and the Hub has not heard of that yet.
    let id = pair.send(pair.payload("S-1", "archive", json!({}), seen("backlog")));
    let delete = "DELETE FROM shared_board";
    let database = pair.mac.dir.path().join("scrum.db");
    let database = rusqlite::Connection::open(database).expect("open");
    database.execute(delete, []).expect("forget");
    let before = pair.state();
    pair.step();
    let (kind, answer) = pair.answer(&id).expect("an answer");
    assert_eq!(
        (&*kind, &answer["code"]),
        ("not_changed", &json!("no_board"))
    );
    assert_eq!(answer["reason"], "this board is not on mac any more");
    assert_eq!(pair.state(), before);
}

#[test]
fn what_the_human_has_not_seen_is_not_changed() {
    let mut pair = Pair::new();
    let board = pair.demo.id;
    let stale = |pair: &mut Pair, key: &str, action: &str, args: Value, seen: Value| {
        let before = pair.state();
        let (kind, answer) = pair.ask(key, action, args, seen);
        assert_eq!(
            (&*kind, &answer["code"]),
            ("not_changed", &json!("stale")),
            "{answer}"
        );
        assert_eq!(pair.state(), before, "{action}");
        if !key.is_empty() {
            assert_eq!(answer["last_entry"], pair.last_entry(key), "{action}");
        }
        (
            answer["reason"].as_str().unwrap_or_default().to_string(),
            answer["now"].clone(),
        )
    };

    let (why, now) = stale(
        &mut pair,
        "S-4",
        "move",
        json!({ "to": "ready" }),
        seen("ready"),
    );
    // It could not go there from Ready either, but that is not what matters.
    assert_eq!(
        (&*why, now),
        ("S-4 is In Progress now", seen("in_progress"))
    );
    for (action, args) in [
        ("block", json!({ "reason": null })),
        ("unblock", json!({ "reason": null })),
        ("rank", json!({ "after": "S-1" })),
        ("archive", json!({})),
        ("add_dependency", json!({ "on": "S-1" })),
    ] {
        let (_, now) = stale(&mut pair, "S-4", action, args, seen("ready"));
        assert_eq!(now, seen("in_progress"), "{action}");
    }

    // It was returned and reported again while somebody read the first report.
    let first = pair.seen_review("S-6");
    let database = rusqlite::Connection::open(pair.mac.dir.path().join("scrum.db")).expect("open");
    let earlier = "UPDATE item_event SET at = '2026-12-28T22:47:03Z'";
    database.execute(earlier, []).expect("some time ago");
    let old = pair.seen_review("S-6");
    assert_ne!(first, old);
    let store = &mut pair.mac.store;
    let report = store.report_completion(board, "S-6", "once more", None);
    report.expect("report");
    let new = pair.seen_review("S-6");
    assert_eq!(new["since"], old["since"]);
    for (action, args) in [("accept", json!({})), ("rework", json!({ "reason": "no" }))] {
        let (why, now) = stale(&mut pair, "S-6", action, args, old.clone());
        let at = new["reported_at"].as_str().expect("a time");
        assert_eq!(why, format!("S-6 was reported again at {at}"));
        assert_eq!(now, json!({ "reported_at": at }));
    }
    for status in [Status::InProgress, Status::Review] {
        pair.mac
            .store
            .move_item(board, "S-6", status)
            .expect("move");
    }
    let again = pair.seen_review("S-6");
    let (why, now) = stale(&mut pair, "S-6", "accept", json!({}), new.clone());
    assert_eq!(why, "S-6 has no Completion Report any more");
    assert_eq!(now["reported_at"], Value::Null);
    assert_eq!(
        (&now["since"], &again["reported_at"]),
        (&again["since"], &Value::Null)
    );
    let mut without_time = again.clone();
    without_time["since"] = old["since"].clone();
    let (why, _) = stale(&mut pair, "S-6", "accept", json!({}), without_time);
    assert!(why.starts_with("S-6 came to Review again at "), "{why}");
    let moved = pair.mac.store.move_item(board, "S-6", Status::Done);
    moved.expect("move");
    let (why, now) = stale(&mut pair, "S-6", "accept", json!({}), again);
    assert_eq!((&*why, &now["status"]), ("S-6 is Done now", &json!("done")));

    // Somebody else has edited it. Blanks around a text and other fields do not matter.
    let edit = ItemEdit {
        title: Some("their title".to_string()),
        description: Some(Some("their text".to_string())),
        ..ItemEdit::default()
    };
    let edited = pair.mac.store.update_item(board, "S-1", &edit, None);
    edited.expect("edit");
    let fields = json!({ "title": "mine", "description": "my text", "priority": 1 });
    let was = json!({ "title": "work 1", "description": null, "priority": 3 });
    let args = json!({ "fields": fields });
    let (why, now) = stale(&mut pair, "S-1", "edit", args, was);
    assert_eq!(
        why,
        "changed on the board in the meantime: title, description"
    );
    assert_eq!(
        now,
        json!({ "title": "their title", "description": "their text" })
    );
    let args = json!({ "fields": { "title": "mine" } });
    let (kind, _) = pair.ask("S-1", "edit", args, json!({ "title": " their title\n" }));
    assert_eq!(kind, "changed");

    // Another sprint, or none.
    let in_old = json!({ "sprint": "m2" });
    for (key, action) in [("S-1", "add_to_sprint"), ("S-3", "remove_from_sprint")] {
        let status = if key == "S-1" { "backlog" } else { "ready" };
        let (why, now) = stale(&mut pair, key, action, in_old.clone(), seen(status));
        assert_eq!(
            (&*why, now),
            (
                "m2 is not the active sprint any more",
                json!({ "sprint": "m3" })
            )
        );
    }
    let new = json!({ "sprint": "m2", "fields": { "title": "new" } });
    let (_, now) = stale(&mut pair, "", "create", new.clone(), json!({}));
    assert_eq!(now, json!({ "sprint": "m3" }));
    database
        .execute("UPDATE sprint SET state = 'closed'", [])
        .expect("close");
    let (_, now) = stale(&mut pair, "", "create", new, json!({}));
    assert_eq!(now, json!({ "sprint": null }));

    // Archived meanwhile.
    pair.mac.store.archive_item(board, "S-1").expect("archive");
    let (why, now) = stale(
        &mut pair,
        "S-1",
        "move",
        json!({ "to": "ready" }),
        seen("backlog"),
    );
    assert_eq!(
        (&*why, now),
        ("S-1 is archived now", json!({ "archived": true }))
    );
}

#[test]
fn what_is_as_wanted_already_is_not_written_again() {
    let mut pair = Pair::new();
    let was = json!({ "title": "before", "points": 1 });
    for (key, action, args, seen) in [
        // Somebody was faster, and the one that asks has not seen that yet.
        ("S-3", "move", json!({ "to": "ready" }), seen("backlog")),
        (
            "S-3",
            "add_to_sprint",
            json!({ "sprint": "m3" }),
            seen("backlog"),
        ),
        (
            "S-1",
            "remove_from_sprint",
            json!({ "sprint": "m3" }),
            seen("ready"),
        ),
        ("S-8", "archive", json!({}), seen("ready")),
        ("S-7", "unarchive", json!({}), seen("ready")),
        (
            "S-2",
            "add_dependency",
            json!({ "on": "S-1" }),
            seen("ready"),
        ),
        (
            "S-3",
            "remove_dependency",
            json!({ "on": "S-1" }),
            seen("backlog"),
        ),
        (
            "S-1",
            "edit",
            json!({ "fields": { "title": "work 1 ", "points": 2 } }),
            was,
        ),
    ] {
        let before = pair.state();
        let (kind, answer) = pair.ask(key, action, args, seen);
        assert_eq!(kind, "changed", "{answer}");
        assert_eq!(
            (&answer["key"], &answer["notes"]),
            (&json!(key), &json!([]))
        );
        assert_eq!(answer["last_entry"], pair.last_entry(key), "{action}");
        assert_eq!(pair.state(), before, "{action}");
    }

    // What is left of an edit is written.
    let args = json!({ "fields": { "title": "work 1", "points": 5 } });
    let was = json!({ "title": "before", "points": 2 });
    let (kind, _) = pair.ask("S-1", "edit", args, was);
    assert_eq!(kind, "changed");
    let item = pair.mac.store.get_item(pair.demo.id, "S-1").expect("read");
    assert_eq!(item.expect("there").points, Some(5));
}

#[test]
fn only_who_may_change_the_board_does_and_hears_why_not() {
    let archive = |pair: &Pair| pair.payload("S-7", "archive", json!({}), seen("done"));
    let refused = |pair: &mut Pair, payload: Value| {
        let (before, id) = (pair.state(), pair.send(payload));
        pair.step();
        let (kind, answer) = pair.answer(&id).expect("an answer");
        assert_eq!(
            (&*kind, &answer["code"]),
            ("not_changed", &json!("not_allowed"))
        );
        assert_eq!(pair.state(), before);
        answer["reason"].as_str().unwrap_or_default().to_string()
    };
    let expected = "mac does not let mini change this board";

    // The human has not allowed it, or not any more.
    let mut pair = Pair::new();
    for settings in [
        "",
        "[machines.mini]\nmay_change = false\n",
        "[machines.air]\nmay_change = true\n",
    ] {
        pair.config = toml::from_str(settings).expect("config");
        let payload = archive(&pair);
        assert_eq!(refused(&mut pair, payload), expected);
    }
    // Nothing is looked at that comes after that.
    pair.hub.leave_unchecked("change");
    let payload = pair.payload("S-99", "transfer", json!({}), json!({}));
    assert_eq!(refused(&mut pair, payload), expected);

    // The settings at the moment of acting count, and not those when it came.
    let request = pair.send(archive(&pair));
    pair.mac
        .store
        .in_one_transaction(|_| Ok(()))
        .expect("nothing");
    let allowed: Config = toml::from_str(ALLOWED).expect("config");
    let taken_back = Config::default();
    check_in_with(&mut pair.mac.store, &allowed, &Keeps).expect("a step");
    assert_eq!(pair.mac.store.change_requests().expect("read").len(), 1);
    changes::make(&mut pair.mac.store, &|| taken_back.clone()).expect("make");
    pair.step();
    assert_eq!(
        pair.answer(&request).expect("an answer").1["code"],
        "not_allowed"
    );

    // Nobody knows what the settings say.
    pair.config = Config {
        settings_unreadable: true,
        ..Config::default()
    };
    let payload = archive(&pair);
    let id = pair.send(payload);
    pair.step();
    assert_eq!(pair.answer(&id).expect("an answer").1["code"], "failed");

    // It has the name of another one in the message, or the Hub says so.
    let mut pair = Pair::new();
    pair.hub.leave_unchecked("change");
    let mut payload = archive(&pair);
    payload["machine"] = json!("air");
    assert_eq!(
        refused(&mut pair, payload),
        "mac does not let air change this board"
    );
    let invitation = connection::invite(&mut pair.mac.store, "air").expect("invite");
    let mut air = Computer::new();
    connection::connect(&mut air.store, &invitation.code).expect("connect");
    pair.hub.join("demo", "air");
    pair.hub.swap_names("air", "mini");
    // Whoever controls the Hub wants `air` to be taken for `mini`, which is allowed.
    std::mem::swap(&mut pair.mini, &mut air);
    let mut payload = archive(&pair);
    payload["machine"] = json!("air");
    let why = refused(&mut pair, payload);
    assert_eq!(why, "mac does not let air change this board");
}

#[test]
fn a_machine_that_has_left_the_board_changes_nothing() {
    let mut pair = Pair::new();
    let id = pair.send(pair.payload("S-7", "archive", json!({}), seen("done")));
    let sent = pair.hub.messages().pop().expect("the request");
    pair.hub.leave("demo", "mini");
    pair.step();
    // A Hub that works does not hand it over any more.
    pair.hub.put_message(sent);
    let before = pair.state();
    check_in_with(&mut pair.mac.store, &pair.config, &Keeps).expect("a step");
    assert_eq!(pair.mac.store.change_requests().expect("read").len(), 1);
    changes::make(&mut pair.mac.store, &|| pair.config.clone()).expect("make");
    let answer = pair.mac.store.outgoing_messages().expect("read").remove(0);
    assert!(
        answer
            .payload
            .contains("mac does not let mini change this board")
    );
    pair.step();
    assert_eq!(pair.state(), before);
    // The Hub does not take that either, which is no trouble here.
    assert_eq!(pair.answer(&id), None);
    let status = pair.mac.store.message_status().expect("status");
    assert_eq!((status.unsent, status.last_problem), (0, None));
}

/// Its first message may be faster than the list of those that have joined.
#[test]
fn a_machine_that_has_just_joined_may_ask_at_once() {
    let mut pair = Pair::new();
    let forget = "UPDATE shared_board SET machine_ids = NULL";
    for forget in [forget, "UPDATE shared_board SET machine_ids = '[]'"] {
        let id = pair.send(pair.payload("S-7", "archive", json!({}), seen("done")));
        check_in_with(&mut pair.mac.store, &pair.config, &Keeps).expect("a step");
        let database = pair.mac.dir.path().join("scrum.db");
        let database = rusqlite::Connection::open(database).expect("open");
        assert_eq!(database.execute(forget, []).expect("forget"), 1);
        pair.step();
        assert_eq!(pair.answer(&id).expect("an answer").0, "changed");
    }
}

#[test]
fn a_request_that_comes_too_late_or_was_changed_has_no_effect_and_no_answer() {
    let mut pair = Pair::new();
    let before = pair.state();
    let late = pair.send(pair.payload("S-7", "archive", json!({}), seen("done")));
    pair.hub.set_clock_ahead(SignedDuration::from_secs(31));
    pair.step();
    assert_eq!((pair.answer(&late), pair.state()), (None, before.clone()));
    assert!(pair.hub.messages().iter().all(|message| message.is_done));

    // It came in time, and somebody else was busy for too long.
    pair.hub.set_clock_ahead(SignedDuration::ZERO);
    pair.step();
    let id = pair.send(pair.payload("S-7", "archive", json!({}), seen("done")));
    check_in_with(&mut pair.mac.store, &pair.config, &Keeps).expect("a step");
    assert_eq!(pair.mac.store.change_requests().expect("read").len(), 1);
    pair.hub.set_clock_ahead(SignedDuration::from_secs(31));
    pair.step();
    assert_eq!((pair.answer(&id), pair.state()), (None, before.clone()));
    assert!(pair.mac.store.change_requests().expect("read").is_empty());

    pair.hub.set_clock_ahead(SignedDuration::ZERO);
    pair.step();
    let id = pair.send(pair.payload("S-7", "archive", json!({}), seen("done")));
    pair.hub.change_messages(|message| {
        message.payload = message.payload.replace("S-7", "S-4");
    });
    pair.step();
    assert_eq!((pair.answer(&id), pair.state()), (None, before));
}

#[test]
fn a_request_is_carried_out_once_at_most() {
    let mut pair = Pair::new();
    let args = json!({ "sprint": null, "fields": { "title": "new" } });
    let id = pair.send(pair.payload("", "create", args.clone(), json!({})));
    pair.step();
    assert!(pair.answer(&id).is_some());
    let after = pair.state();
    // The Hub sends it once more, or has lost that it is done.
    pair.hub.change_messages(|message| {
        if message.id == id {
            (message.is_done, message.is_taken) = (false, false);
        }
    });
    pair.step();
    assert_eq!(pair.state(), after);
    assert!(pair.answer(&id).is_some());
    let asked = pair.hub.messages().into_iter().find(|it| it.id == id);
    assert!(asked.expect("the request").is_done);

    // Whoever carries it out is killed right after it has taken it.
    let id = pair.send(pair.payload("", "create", args, json!({})));
    check_in_with(&mut pair.mac.store, &pair.config, &Keeps).expect("a step");
    for request in pair.mac.store.change_requests().expect("read") {
        let store = &mut pair.mac.store;
        let taken = store.in_one_transaction(|it| it.take_change_request(&request));
        assert!(taken.expect("take"));
    }
    pair.step();
    assert_eq!((pair.answer(&id), pair.state()), (None, after));
}

/// The one that is second sees what the first has done.
#[test]
fn several_requests_for_an_item_are_carried_out_in_their_order() {
    let mut pair = Pair::new();
    let ids = [
        pair.send(pair.payload("S-1", "move", json!({ "to": "ready" }), seen("backlog"))),
        pair.send(pair.payload("S-1", "move", json!({ "to": "in_progress" }), seen("ready"))),
        pair.send(pair.payload("S-1", "move", json!({ "to": "cancelled" }), seen("backlog"))),
    ];
    pair.step();
    let [first, second, third] = ids.map(|id| pair.answer(&id).expect("an answer"));
    assert_eq!(
        (&*first.0, &first.1["status"]),
        ("changed", &json!("ready"))
    );
    assert_eq!(
        (&*second.0, &second.1["status"]),
        ("changed", &json!("in_progress"))
    );
    assert_eq!(
        (&*third.0, &third.1["now"]),
        ("not_changed", &seen("in_progress"))
    );
}

/// What the human would read here as well.
#[test]
fn the_answer_has_the_remarks_that_this_computer_would_show() {
    let mut pair = Pair::new();
    pair.config.wip_limits.in_progress = Some(1);
    let (_, answer) = pair.ask("S-3", "move", json!({ "to": "in_progress" }), seen("ready"));
    let notes = answer["notes"].as_array().expect("a list");
    assert_eq!(notes.len(), 1, "{answer}");
    assert!(
        notes[0]
            .as_str()
            .is_some_and(|note| note.contains("In Progress")),
        "{answer}"
    );

    let (_, answer) = pair.ask("S-4", "archive", json!({}), seen("in_progress"));
    let expected = "S-4 was In Progress; archiving removes it from sprint stats";
    assert_eq!(answer["notes"], json!([expected]));
    let database = rusqlite::Connection::open(pair.mac.dir.path().join("scrum.db")).expect("open");
    let close = "UPDATE sprint SET state = 'closed'";
    database.execute(close, []).expect("close");
    let (_, answer) = pair.ask("S-4", "unarchive", json!({}), seen("in_progress"));
    let expected = "the sprint of S-4 is closed, so it returned to the Backlog";
    assert_eq!(answer["notes"], json!([expected]));
}

/// Another machine only learns from the copy whether it may ask.
#[test]
fn the_copies_say_who_may_change_the_boards() {
    let mut pair = Pair::new();
    let shown = |pair: &Pair| {
        let allowed = pair.mac.store.shown_allowed_machines().expect("read");
        allowed.into_iter().collect::<Vec<_>>()
    };
    pair.hub.watch("demo", true);
    pair.step();
    assert_eq!(shown(&pair), ["mini"]);
    // It needs no permission of its own, and a file that cannot be read says nothing new.
    pair.config = toml::from_str("[machines.mac]\nmay_change = true\n").expect("config");
    pair.config.settings_unreadable = true;
    pair.step();
    assert_eq!(shown(&pair), ["mini"]);
    pair.config.settings_unreadable = false;
    super::super::shared_boards::tests::let_a_minute_pass(&pair.mac);
    pair.step();
    assert_eq!(shown(&pair), [""; 0]);
}
