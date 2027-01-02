//! Another machine asks the main machine of a board to change it. The requests are those that the
//! hub hands over, and processes of the main machine do the rest.

use std::fs;
use std::process::Command;

use jiff::{SignedDuration, Timestamp};
use serde_json::{Value, json};

use crate::auto_review::succeeded;
use crate::common::{git_run, list_agent, list_agents, wait_until, write_config};
use crate::joined_boards::{LiveConnection, herdr_log, json_of};
use crate::messages::{main_machine, send, signed};
use crate::test_hub::TestHub;
use crate::watch::Home;

const ALLOWED: &str = "[machines.mini]\nmay_change = true\n";

/// `mini` asks `mac`, with what the human there has seen of the item.
fn ask(
    (hub, mac): (&TestHub, &Home),
    number: usize,
    key: &str,
    action: &str,
    args: Value,
) -> String {
    let shown = json_of(mac, &["item", "show", key, "--json"]);
    let mut seen = json!({ "status": shown["item"]["status"] });
    if ["accept", "rework"].contains(&action) {
        let events = shown["events"].as_array().expect("a list").iter().rev();
        let at = |mut found: Box<dyn Iterator<Item = &Value> + '_>| {
            found
                .next()
                .map_or(Value::Null, |event| event["at"].clone())
        };
        let entered = events
            .clone()
            .filter(|event| event["to_status"] == "review" && event["from_status"] != "review");
        seen["since"] = at(Box::new(entered));
        seen["reported_at"] = at(Box::new(
            events.filter(|it| it["kind"] == "completion_reported"),
        ));
    }
    let until = Timestamp::now() + SignedDuration::from_secs(30);
    let payload = json!({
        "format": 1, "key": key, "machine": "mini", "expires_at": until.to_string(),
        "action": action, "args": args, "seen": seen,
    });
    // What a test writes by hand is checked as a request that a machine sends would be. A test
    // that sends one which is wrong on purpose calls `hub.leave_unchecked("change")` first and
    // says why there.
    let id = format!("6f1f7c1e-0000-4000-8000-{number:012}");
    let message = signed(hub, mac, ("mini", "mac"), &id, "change", &payload, None);
    if let Err(problem) = hub.check_change(&message) {
        panic!("the change request is not as in the protocol: {problem}");
    }
    hub.put_message(message);
    id
}

/// What `mac` has answered to the message with this id, one answer at most.
fn answer(hub: &TestHub, id: &str) -> Option<Value> {
    let messages = hub.messages().into_iter();
    let answers = messages.filter(|it| it.contents()["message"] == json!(id));
    let answers: Vec<_> = answers.collect();
    assert!(answers.len() < 2, "{answers:?}");
    let answer = answers.first()?;
    let mut contents = answer.contents();
    contents["kind"] = json!(answer.kind);
    Some(contents)
}

fn answered(hub: &TestHub, id: &str) -> Value {
    wait_until("an answer", || answer(hub, id).is_some());
    answer(hub, id).expect("an answer")
}

fn status(mac: &Home, key: &str) -> Value {
    json_of(mac, &["item", "show", key, "--json"])["item"]["status"].clone()
}

/// The entries of the history of an item that `mini` has asked for, with their notes.
fn asked_for(mac: &Home, key: &str) -> Vec<(String, String)> {
    let shown = json_of(mac, &["item", "show", key, "--json"]);
    let events = shown["events"].as_array().expect("a list").iter();
    let asked = events.filter(|event| event["from_machine"] == "mini");
    let text = |value: &Value| value.as_str().unwrap_or_default().to_string();
    asked
        .map(|event| (text(&event["kind"]), text(&event["note"])))
        .collect()
}

/// A command whose Herdr is the one of the live connection.
fn with_herdr(mac: &Home, args: &[&str]) -> Command {
    let mut command = mac.command(args);
    command.env("FAKE_HERDR_LOG", herdr_log(mac));
    command
}

/// An item in Review, with a report.
fn in_review(mac: &Home, key: &str) {
    for to in ["ready", "in-progress"] {
        mac.ok(&["item", "move", key, to]);
    }
    mac.ok(&["item", "move", key, "review", "--summary", "it works"]);
}

/// A check that goes on while the file `hold` exists, and kills the process that carries out the
/// request if `kill` does. That one has the check run by a process of its own.
fn check() -> String {
    let tests = std::process::id();
    format!(
        r#"
[dod]
enforce = "block"
items = [{{ text = "tests pass", check = """
echo begin >> ../ran
while test -f ../hold && kill -0 {tests} 2>/dev/null; do sleep 0.02; done
if test -f ../kill; then rm ../kill; kill -9 $(/bin/ps -o ppid= -p $PPID) $PPID; exit 1; fi
test ! -f ../fail""" }}]
"#
    )
}

fn runs(mac: &Home) -> usize {
    let ran = fs::read_to_string(mac.path("ran")).unwrap_or_default();
    ran.lines().count()
}

#[test]
fn others_are_served_while_an_accepted_item_is_checked() {
    let hub = TestHub::start();
    let mac = main_machine(&hub);
    mac.configure(&format!("{ALLOWED}{}", check()));
    for title in ["one", "two"] {
        mac.ok(&["item", "new", title]);
    }
    in_review(&mac, "S-1");
    fs::write(mac.path("hold"), "").expect("write");
    let _live = LiveConnection::of(&mac);

    let accept = ask((&hub, &mac), 1, "S-1", "accept", json!({}));
    let said = answered(&hub, &accept);
    let told = ["kind", "key", "status", "next", "notes"].map(|field| &said[field]);
    let expected = json!(["changed", "S-1", "review", "checking", []]);
    assert_eq!(json!(told), expected);
    // The answer comes before the check begins.
    wait_until("the check runs", || runs(&mac) == 1);

    // The live connection, and the next request.
    let unknown = json!({ "format": 1, "key": "S-2", "dispatch": null });
    let unknown = send(&hub, &mac, 2, "from_the_future", &unknown);
    assert_eq!(answered(&hub, &unknown)["kind"], "not_understood");
    let moved = ask((&hub, &mac), 3, "S-2", "move", json!({ "to": "ready" }));
    assert_eq!(answered(&hub, &moved)["status"], "ready");
    assert_eq!((status(&mac, "S-1"), runs(&mac)), (json!("review"), 1));

    fs::remove_file(mac.path("hold")).expect("remove");
    wait_until("accepted", || status(&mac, "S-1") == "done");
    assert_eq!(
        asked_for(&mac, "S-1"),
        [("moved".to_string(), String::new())]
    );
    assert_eq!(answer(&hub, &accept), Some(said));
    let shown = mac.ok(&["item", "show", "S-1"]);
    assert!(shown.contains("review -> done, from mini"), "{shown}");
    mac.configure(&format!("{ALLOWED}alias = \"M6 主机\"\n"));
    let shown = mac.ok(&["item", "show", "S-1"]);
    assert!(shown.contains("review -> done, from M6 主机"), "{shown}");
}

/// A computer with the background timer only.
#[test]
fn what_was_begun_is_not_done_again_and_the_history_says_what_became_of_it() {
    let hub = TestHub::start();
    let mac = main_machine(&hub);
    mac.configure(&format!("{ALLOWED}{}", check()));
    mac.ok(&["item", "new", "one"]);
    in_review(&mac, "S-1");
    mac.ok(&["watch", "install"]);
    let ticks_until = |what: &str, done: &dyn Fn() -> bool| {
        wait_until(what, || {
            mac.tick();
            done()
        });
    };

    fs::write(mac.path("kill"), "").expect("write");
    let killed = ask((&hub, &mac), 1, "S-1", "accept", json!({}));
    ticks_until("killed", &|| runs(&mac) == 1 && !mac.path("kill").exists());
    ticks_until("the answer", &|| answer(&hub, &killed).is_some());
    for _ in 0..2 {
        mac.tick();
    }
    assert_eq!((status(&mac, "S-1"), runs(&mac)), (json!("review"), 1));
    assert_eq!(asked_for(&mac, "S-1"), []);

    fs::write(mac.path("fail"), "").expect("write");
    let fails = ask((&hub, &mac), 2, "S-1", "accept", json!({}));
    ticks_until("checked", &|| !asked_for(&mac, "S-1").is_empty());
    ticks_until("the answer", &|| answer(&hub, &fails).is_some());
    assert_eq!(answer(&hub, &fails).expect("an answer")["next"], "checking");
    let [(kind, why)] = &*asked_for(&mac, "S-1") else {
        panic!("{:?}", asked_for(&mac, "S-1"));
    };
    assert_eq!(kind, "change_failed");
    assert!(
        why.starts_with("S-1 does not meet the Definition of Done: tests pass"),
        "{why}"
    );
    assert_eq!(status(&mac, "S-1"), "review");

    fs::remove_file(mac.path("fail")).expect("remove");
    ask((&hub, &mac), 3, "S-1", "accept", json!({}));
    ticks_until("accepted", &|| status(&mac, "S-1") == "done");
}

/// A computer that shares its board, with S-1 In Progress. Its agent works in a worktree, in which
/// it has made a commit.
fn at_work(hub: &TestHub, settings: &str) -> Home {
    let mac = main_machine(hub);
    let settings = format!("workspace_mode = \"worktree\"\n{ALLOWED}{settings}");
    write_config(&mac.path("config"), &settings);
    mac.ok(&["item", "new", "one"]);
    mac.ok(&["item", "move", "S-1", "ready"]);
    let start = with_herdr(&mac, &["item", "start", "S-1", "--agent", "claude"]).output();
    succeeded(start.expect("start"));
    let checkout = mac.path("herdr.log.state/wt-checkout");
    fs::write(checkout.join("work.txt"), "change\n").expect("write");
    git_run(&checkout, &["add", "work.txt"]);
    git_run(&checkout, &["commit", "--quiet", "-m", "feature"]);
    mac
}

/// The same with S-1 in Review.
fn with_worktree(hub: &TestHub, settings: &str) -> (Home, LiveConnection) {
    let mac = at_work(hub, settings);
    mac.ok(&["item", "move", "S-1", "review", "--summary", "it works"]);
    let live = LiveConnection::of(&mac);
    (mac, live)
}

/// How often the log of Herdr has `text`.
fn logged(mac: &Home, text: &str) -> usize {
    let log = fs::read_to_string(herdr_log(mac)).expect("the log");
    log.matches(text).count()
}

#[test]
fn a_returned_item_goes_to_its_agent_or_to_a_new_one() {
    let hub = TestHub::start();
    let (mac, _live) = with_worktree(&hub, "");
    let item = json_of(&mac, &["item", "show", "S-1", "--json"])["item"].clone();
    let [agent, pane] = ["agent_name", "pane_id"].map(|field| item[field].as_str().expect(field));
    list_agent(&herdr_log(&mac), agent, pane, "idle");
    let returned = |reason: &str| ("rework_requested".to_string(), reason.to_string());
    let (once, subject) = ("send it only once", "the subject is missing");

    let first = ask((&hub, &mac), 1, "S-1", "rework", json!({ "reason": once }));
    let said = answered(&hub, &first);
    let told = ["kind", "status", "next"].map(|field| &said[field]);
    assert_eq!(json!(told), json!(["changed", "review", "returning"]));
    wait_until("returned", || status(&mac, "S-1") == "in_progress");
    assert_eq!(asked_for(&mac, "S-1"), [returned(once)]);
    assert_eq!((logged(&mac, once), logged(&mac, "agent start ")), (1, 1));

    // By the rules of this computer, which starts another one.
    mac.ok(&["item", "move", "S-1", "review", "--summary", "once only"]);
    list_agents(&herdr_log(&mac), &[]);
    let second = ask(
        (&hub, &mac),
        2,
        "S-1",
        "rework",
        json!({ "reason": subject }),
    );
    assert_eq!(answered(&hub, &second)["next"], "returning");
    wait_until("returned", || status(&mac, "S-1") == "in_progress");
    assert_eq!(asked_for(&mac, "S-1"), [returned(once), returned(subject)]);
    assert_eq!(
        (logged(&mac, subject), logged(&mac, "agent start ")),
        (1, 2)
    );
}

/// Nobody can start an agent from another machine, except for the one that an item is returned to.
#[test]
fn no_reviewer_starts_for_an_item_that_another_machine_moves_to_review() {
    let hub = TestHub::start();
    let mac = at_work(&hub, "[review]\nauto = true\n");
    let _live = LiveConnection::of(&mac);
    let sync = || {
        for _ in 0..2 {
            succeeded(with_herdr(&mac, &["sync"]).output().expect("sync"));
        }
    };
    let review = || json_of(&mac, &["item", "show", "S-1", "--json"])["auto_review"].clone();
    let started = ["agent start ", "tab create", "pane run"];
    let started = || started.map(|what| logged(&mac, what));
    let before = started();

    let args = json!({ "to": "review" });
    let moved = ask((&hub, &mac), 1, "S-1", "move", args);
    let said = answered(&hub, &moved);
    assert_eq!(
        (&said["kind"], &said["status"]),
        (&json!("changed"), &json!("review"))
    );
    let notes = said["notes"].to_string();
    assert!(notes.contains("Automatic Review does not begin"), "{notes}");
    sync();
    assert_eq!((review(), started()), (Value::Null, before));

    // The same on this computer.
    mac.ok(&["item", "move", "S-1", "in-progress"]);
    let here = with_herdr(&mac, &["item", "move", "S-1", "review"]).output();
    succeeded(here.expect("move"));
    sync();
    assert_ne!(review(), Value::Null);
    assert_ne!(started(), before);
}

#[test]
fn an_accepted_item_is_merged_as_if_it_was_accepted_here() {
    let hub = TestHub::start();
    let finalize = "[finalize]\nagent = \"claude\"\nbase_branch = \"main\"\n";
    let (mac, _live) = with_worktree(&hub, finalize);
    let accept = ask((&hub, &mac), 1, "S-1", "accept", json!({}));
    let said = answered(&hub, &accept);
    let told = ["kind", "status", "next"].map(|field| &said[field]);
    assert_eq!(json!(told), json!(["changed", "review", "merging"]));
    wait_until("a Finalizer", || {
        let shown = json_of(&mac, &["item", "show", "S-1", "--json"]);
        shown["finalize"]["state"] == "pending"
    });
    let asked = asked_for(&mac, "S-1");
    assert!(
        matches!(&*asked, [(kind, _)] if kind.starts_with("finalize_")),
        "{asked:?}"
    );
    assert_eq!(status(&mac, "S-1"), "review");

    // It is being merged, which the other machine has not seen yet.
    let rework = json!({ "reason": "wait" });
    let rework = ask((&hub, &mac), 2, "S-1", "rework", rework);
    let said = answered(&hub, &rework);
    assert_eq!(
        (&said["kind"], &said["code"]),
        (&json!("not_changed"), &json!("refused"))
    );
    let reason = said["reason"].as_str().expect("a reason");
    assert!(reason.contains("S-1 is being merged by"), "{reason}");
}

#[test]
fn the_settings_of_this_computer_say_who_may_change_its_boards() {
    let hub = TestHub::start();
    let mac = main_machine(&hub);
    mac.ok(&["item", "new", "one"]);
    let may_change = |name: &str| {
        let status = json_of(&mac, &["hub", "status", "--json"]);
        let machines = status["machines"].as_array().expect("a list").iter();
        let mut machines = machines.filter(|machine| machine["name"] == name);
        machines.next().expect("the machine")["may_change"].clone()
    };
    let text = "may change the boards of this computer";
    assert_eq!(may_change("mini"), false);
    assert!(!mac.ok(&["hub", "status"]).contains(text));

    mac.configure(ALLOWED);
    assert_eq!(may_change("mini"), true);
    assert!(mac.ok(&["hub", "status"]).contains(text));
    let listed = mac.ok(&["config", "list"]);
    assert!(
        listed.contains("[machines.mini] may_change = true"),
        "{listed}"
    );
    assert!(String::from_utf8_lossy(&mac.run(&["doctor"]).stdout).contains(text));

    // No command asks another machine for a change: its agents could use that as well.
    let help = mac.ok(&["hub", "--help"]);
    assert!(!help.contains("change"), "{help}");
}
