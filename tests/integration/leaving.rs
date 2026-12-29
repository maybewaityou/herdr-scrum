//! `hub away` and `hub back` on the computer that leaves itself, `mini`. The main machine `mac`
//! gives the items to `air`, as in [`crate::away`].

use std::process::Stdio;

use jiff::{SignedDuration, Timestamp};
use serde_json::{Value, json};

use crate::auto_review::succeeded;
use crate::away::{NOT_HERE, json_of, three};
use crate::common::*;
use crate::dispatching::payload;
use crate::messages::signed;
use crate::progress_from_machines::wait_until_saved;
use crate::reports_from_machines::*;
use crate::watch::Home;

/// As [`three`], with the board of `mac` joined at `mini`.
fn joined(items: usize) -> Machines {
    let machines = three(items, NOT_HERE);
    let join = "INSERT INTO joined_board (board_id, hub_board_id, slug, main_machine_id,
                                          main_machine, is_new)
                SELECT (SELECT id FROM board WHERE slug = 'demo'), hub_board_id, 'demo',
                       main_machine, 'mac', 0
                FROM received_dispatch LIMIT 1";
    let joined = database(&machines.mini).execute(join, []);
    assert_eq!(joined.expect("join"), 1);
    machines
}

/// What `mini` has said about being away, oldest first.
fn said(machines: &Machines) -> Vec<Value> {
    let messages = machines.hub.messages().into_iter();
    let said = messages.filter(|message| message.kind == "away");
    said.map(|message| payload(&message)).collect()
}

/// Whether the last of the work on S-1 is at the hub.
fn has_last_of_the_work(machines: &Machines) -> bool {
    let mut messages = machines.hub.messages().into_iter();
    messages.any(|message| message.kind == "progress" && payload(&message)["last"] == true)
}

/// Run it on `mini` while `mac` does its steps, as its own timer or live connection has it do.
fn run_while_mac_goes_on(machines: &Machines, args: &[&str]) -> std::process::Output {
    let mut command = machines.mini.command(args);
    let command = command.stdout(Stdio::piped()).stderr(Stdio::piped());
    let mut process = command.spawn().expect("start");
    wait_until("it has ended", || {
        machines.mac_goes_on();
        process.try_wait().expect("ask").is_some()
    });
    process.wait_with_output().expect("its output")
}

fn text_of(bytes: Vec<u8>) -> String {
    String::from_utf8(bytes).expect("UTF-8")
}

fn mini_is_away(mac: &Home) -> Value {
    let status = json_of(mac, &["hub", "status", "--json"]);
    let machines = status["machines"].as_array().expect("machines");
    let mini = machines.iter().find(|machine| machine["name"] == "mini");
    mini.expect("mini")["away"].clone()
}

#[test]
fn a_computer_that_is_taken_along_says_so_itself_and_when_it_can_be_disconnected() {
    let machines = joined(2);
    let Machines { mac, mini, .. } = &machines;
    machines.work_at_mini(1, "one", "half");
    wait_until_saved(&machines, "the work is saved", Value::is_object);
    let second = machines.work_at_mini(1, "two", "nearly");
    let reported = machines.is_reported(2);

    // First it says what becomes of the items.
    let why = refused(mini.run(&["hub", "away"]));
    for part in [
        "These go on at another machine, which mac chooses if any can take them. Their agents \
         here are stopped, and all that they have done is sent there first:\n  S-1\n",
        "In Review, and stay there: S-2.\n",
        "mini gets no new items until it is back.\n",
        "mini stays as it is: confirm it in a terminal, or pass --yes",
    ] {
        assert!(why.contains(part), "no {part:?} in {why}");
    }
    assert_eq!(said(&machines), [Value::Null; 0]);

    // Its own name means the same.
    let left = run_while_mac_goes_on(&machines, &["hub", "away", "mini", "--yes"]);
    assert!(left.status.success(), "{left:?}");
    assert_eq!(
        text_of(left.stdout),
        "handed over, with all that was done here: S-1\n\
         mini is away and can be disconnected now; `herdr-scrum hub back` here says that it is \
         back\n"
    );
    let progress = text_of(left.stderr);
    assert!(progress.contains("S-1: handed over to mac\n"), "{progress}");
    assert_eq!(said(&machines), [json!({ "format": 1, "away": true })]);
    assert!(has_last_of_the_work(&machines));

    // `mini` does nothing more from here on, and the work goes on with all that it has done.
    wait_until("the work goes on", || {
        machines.mac_goes_on();
        machines.keys_at_air() == ["S-1"]
    });
    let start = payload(&machines.at_air()[0]);
    assert_eq!(start["continue"]["commit"], second);
    let changes = start["continue"]["changes"].as_str().expect("changes");
    let draft = git(&mac.path("demo"), &["show", &format!("{changes}:draft")]);
    assert_eq!(draft, "nearly");
    assert_eq!(
        (status(mac, 2), machines.on_mac(2)),
        ("review".to_string(), reported)
    );
    assert_eq!(mini_is_away(mac)["keep"], false);
    let shown = mini.ok(&["hub", "status"]);
    assert!(
        shown.contains("that it is away; `herdr-scrum hub back` says that it is back"),
        "{shown}"
    );
    let status = json_of(mini, &["hub", "status", "--json"]);
    assert!(status["said_away_at"].is_string(), "{status}");

    // It gets no new item before it is back. `mac` is not at its keyboard then either.
    let new = |at: usize| {
        mac.ok(&["item", "new", "work"]);
        mac.ok(&["item", "move", &key(at), "ready"]);
        let start = ["item", "start", &key(at), "--anywhere", "--queue", "--json"];
        json_of(mac, &start)["machine"].clone()
    };
    assert_eq!(new(3), "air");
    let back = mini.ok(&["hub", "back"]);
    assert_eq!(back, "mini is back and gets items from mac again\n");
    machines.mac_goes_on();
    assert_eq!(mini_is_away(mac), Value::Null);
    assert_eq!(new(4), "mini");
    let status = json_of(mini, &["hub", "status", "--json"]);
    assert_eq!(status["said_away_at"], Value::Null);
}

#[test]
fn it_says_what_is_not_handed_over_while_the_main_machine_is_offline() {
    let machines = joined(1);
    let Machines { hub, mac, mini, .. } = &machines;
    machines.work_at_mini(1, "one", "half");
    wait_until_saved(&machines, "the work is saved", Value::is_object);
    machines.work_at_mini(1, "two", "nearly");
    hub.last_seen("mac", SignedDuration::from_mins(12));
    let before = Timestamp::now();

    let left = mini.run(&["hub", "away", "--yes", "--json"]);
    assert!(!left.status.success(), "{left:?}");
    let error = text_of(left.stderr);
    let again = "mini is still needed here; run `herdr-scrum hub away` again to go on waiting";
    assert!(error.contains(again), "{error}");
    let json: Value = serde_json::from_slice(&left.stdout).expect("json");
    assert_eq!(
        (&json["can_disconnect"], &json["handed_over"]),
        (&json!(false), &json!([]))
    );
    let item = &json["not_ready"][0];
    assert_eq!(
        (&item["item"], &item["reason"], &item["taken_back"]),
        (&json!("S-1"), &json!("main_machine_offline"), &json!(false))
    );
    // The newest state is at the hub, although the last message was a moment ago.
    let saved = item["saved_as_of"].as_str().expect("a time");
    let saved: Timestamp = saved.parse().expect("a time");
    assert!(saved >= before - SignedDuration::from_secs(1), "{item}");

    let left = mini.run(&["hub", "away", "--yes"]);
    let said = text_of(left.stdout);
    for part in [
        "S-1: not handed over: mac has been offline for 12m; its work is saved as of ",
        "If you disconnect now, mac hands over S-1 from what is saved as soon as it is there. \
         What is done here after that stays on mini.\n",
    ] {
        assert!(said.contains(part), "no {part:?} in {said}");
    }
    assert!(!said.contains("can be disconnected now"), "{said}");

    // `mini` is gone, and `mac` comes back.
    hub.last_seen("mini", SignedDuration::from_mins(3));
    wait_until("the work goes on", || {
        machines.mac_goes_on();
        machines.keys_at_air() == ["S-1"]
    });
    let start = payload(&machines.at_air()[0]);
    let changes = start["continue"]["changes"].as_str().expect("changes");
    let draft = git(&mac.path("demo"), &["show", &format!("{changes}:draft")]);
    assert_eq!(draft, "nearly");
}

#[test]
fn with_keep_it_finishes_what_it_has() {
    let machines = joined(1);
    let Machines { mac, mini, .. } = &machines;
    // Nothing is taken from it, so nobody has to say yes.
    let left = mini.run(&["hub", "away", "--keep"]);
    assert!(left.status.success(), "{left:?}");
    assert_eq!(
        text_of(left.stdout),
        "mini gets no new items; leave it on until it has finished S-1; `herdr-scrum hub back` \
         here says that it is back\n"
    );
    assert_eq!(
        said(&machines),
        [json!({ "format": 1, "away": true, "keep": true })]
    );
    machines.mac_goes_on();
    machines.mac_goes_on();
    assert_eq!(mini_is_away(mac)["keep"], true);
    assert_eq!(status(mac, 1), "in_progress");
    assert_eq!(machines.has_sent("stop"), 0);
}

#[test]
fn a_computer_that_is_only_a_main_machine_changes_nothing() {
    let machines = three(1, NOT_HERE);
    let Machines { mac, .. } = &machines;
    let expected = "mac is the main machine of demo, and has joined no board of another one. Its \
                    boards change only here, so while it is gone, all of them stand still, and \
                    no other machine can go on for it. Nothing was changed";
    for args in [&["hub", "away", "--yes"][..], &["hub", "back"]] {
        let why = refused(mac.run(args));
        assert!(why.contains(expected), "{why}");
    }
    assert_eq!(said(&machines), [Value::Null; 0]);
    let status = json_of(mac, &["hub", "status", "--json"]);
    let away = status["machines"].as_array().expect("machines").iter();
    assert!(away.clone().all(|it| it["away"].is_null()), "{status}");
    assert_eq!(status["said_away_at"], Value::Null);
}

/// `mac` has a version from before there was the message. It answers that once it is there.
#[test]
fn the_human_hears_that_the_main_machine_is_too_old() {
    let machines = joined(1);
    let Machines { hub, mini, .. } = &machines;
    mini.configure("enabled = true");
    hub.last_seen("mac", SignedDuration::from_mins(12));
    refused(mini.run(&["hub", "away", "--yes"]));
    let message = {
        let mut messages = hub.messages().into_iter();
        messages.find(|it| it.kind == "away").expect("the message")
    };
    let answer = json!({
        "format": 1, "key": null, "dispatch": null, "message": message.id,
        "program_version": "0.3.0",
    });
    let id = "6f1f7c1e-0000-4000-8000-000000000002";
    let pair = ("mac", "mini");
    hub.put_message(signed(hub, mini, pair, id, "not_understood", &answer, None));

    for _ in 0..2 {
        succeeded(mini.tick());
    }
    let told = mini.notifications();
    let told: Vec<&str> = told.lines().filter(|it| it.contains("too old")).collect();
    let [told] = told[..] else {
        panic!("{told:?}");
    };
    assert!(
        told.contains("mac hands nothing over and gives this computer items as before"),
        "{told}"
    );
}
