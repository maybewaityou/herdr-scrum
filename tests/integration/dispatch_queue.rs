//! `item start --queue` for items that other machines work on. The hub is a stand-in, and the
//! tests say what the other machines answer.

use jiff::{SignedDuration, Timestamp};
use serde_json::{Value, json};

use crate::common::{git, wait_until};
use crate::dispatching::{AGENT, Machines, key, payload};
use crate::live_connection::Process;
use crate::screen::Screen;
use crate::test_hub::Message;

/// The three items are assigned to `mini`, and as many may be In Progress there.
fn with_limits(limits: &str) -> Machines {
    let machines = Machines::new();
    let config = format!("enabled = true\n[wip_limits]\n{limits}\n");
    machines.mac.configure(&config);
    for key in ["S-1", "S-2", "S-3"] {
        machines.mac.ok(&["item", "edit", key, "--machine", "mini"]);
    }
    machines
}

impl Machines {
    /// The keys of the items that were dispatched, each with the machine.
    fn dispatched(&self) -> Vec<(String, String)> {
        let name = |id: &str| {
            let names = self.hub.machines().into_iter();
            let mut names = names.filter(|name| self.hub.machine_id(name) == id);
            names.next().unwrap_or_default()
        };
        let starts = self.starts().into_iter();
        starts.map(|it| (key(&it), name(&it.to))).collect()
    }

    fn keys(&self) -> Vec<String> {
        self.starts().iter().map(key).collect()
    }

    /// What an item in the queue waits for, or `None` if it is not in there.
    fn waits(&self, key: &str) -> Option<String> {
        let shown = self.mac.ok(&["item", "show", key]);
        let mut lines = shown.lines();
        let line = lines.find_map(|line| line.strip_prefix("  start:       queued to start"))?;
        Some(line.trim_start_matches(" · ").trim().to_string())
    }

    fn started(&self, start: &Message) {
        self.answer_to(start, "started", &json!({ "agent_name": AGENT }));
    }

    fn last_start(&self) -> Message {
        self.starts().pop().expect("a start")
    }

    /// The human has heard this about an item, once, and it is their turn.
    #[track_caller]
    fn is_told(&self, key: &str, why: &str) {
        let shown = self.show(key);
        assert_eq!(shown["item"]["status"], "ready");
        assert_eq!(shown["queued_start"], Value::Null);
        assert_eq!(shown["dispatch"], Value::Null);
        self.tick();
        self.mac.ok(&["sync"]);
        let told = self.mac.notifications();
        let told: Vec<_> = told.lines().filter(|line| line.contains(key)).collect();
        assert_eq!(told.len(), 1, "{told:?}");
        assert!(told[0].contains(why), "{told:?}");
    }
}

fn json_of(text: &str) -> Value {
    serde_json::from_str(text).expect("json")
}

/// `mini` has room for one, and `air` for any number. What was dispatched takes up room from that
/// moment on.
#[test]
fn a_machine_without_room_holds_up_only_its_own_items() {
    let machines = with_limits("in_progress = 1\n[wip_limits.machines]\nair = 9");
    let Machines { hub, mac, .. } = &machines;
    mac.ok(&["hub", "invite", "air"]);
    hub.join("demo", "air");
    hub.last_seen("air", SignedDuration::ZERO);
    for (at, machine) in [(4, "mac"), (5, "mac"), (6, "air"), (7, "air")] {
        let key = format!("S-{at}");
        mac.ok(&["item", "new", "work", "--machine", machine]);
        mac.ok(&["item", "move", &key, "ready"]);
    }
    let queue = ["S-1", "S-2", "S-4", "S-5", "S-6", "S-3", "S-7"];
    let args = [&["item", "start"], &queue[..], &["--queue", "--json"]].concat();
    let started = json_of(&machines.start_here(&args));
    let outcome = |it: &Value| match &it["queued_start"] {
        Value::Null => it["machine"].as_str().unwrap_or("here").to_string(),
        queued => format!("{} ahead", queued["ahead"]),
    };
    let outcomes: Vec<_> = started.as_array().expect("an array").iter().collect();
    let outcomes: Vec<_> = outcomes.into_iter().map(outcome).collect();
    let expected = [
        "mini", "0 ahead", "here", "0 ahead", "air", "1 ahead", "air",
    ];
    assert_eq!(outcomes, expected);
    assert_eq!(started[1]["queued_start"]["machine"], "mini");
    assert_eq!(started[1]["queued_start"]["waits_until_online"], false);
    assert_eq!(started[3]["queued_start"].get("machine"), None);
    let sent = [("S-1", "mini"), ("S-6", "air"), ("S-7", "air")];
    let sent = sent.map(|(key, name)| (key.to_string(), name.to_string()));
    assert_eq!(machines.dispatched(), sent);
    let waits = machines.waits("S-2");
    assert_eq!(
        waits.as_deref(),
        Some("on mini · next once it has room (claude)")
    );

    // Neither the start of the agent there nor another sync makes room.
    machines.started(&machines.starts()[0]);
    assert_eq!(machines.status("S-1"), "in_progress");
    mac.ok(&["sync"]);
    assert_eq!(machines.starts().len(), 3);
    // It ends its work, and the next one follows. S-5 still waits for the one here.
    mac.ok(&["item", "take-back", "S-1"]);
    machines.tick();
    assert_eq!(machines.keys(), ["S-1", "S-6", "S-7", "S-2"]);
    let waits = machines.waits("S-3");
    assert_eq!(
        waits.as_deref(),
        Some("on mini · next once it has room (claude)")
    );
    assert!(machines.waits("S-5").is_some());
    assert_eq!(mac.notifications(), "");
    assert_eq!(machines.waiting_for_the_human(), 0);
}

/// The Base Branch counts as it is when the item is dispatched.
#[test]
fn an_item_follows_what_it_depends_on_with_the_commits_of_that() {
    let machines = with_limits("");
    let mac = &machines.mac;
    machines.tick();
    mac.ok(&["item", "edit", "S-1", "--clear-machine"]);
    mac.ok(&["item", "edit", "S-2", "--clear-machine"]);
    mac.ok(&["item", "depend", "S-2", "--on", "S-1"]);
    mac.ok(&["item", "depend", "S-3", "--on", "S-1"]);

    let args = ["item", "start", "S-2", "S-3", "--on", "mini", "--queue"];
    let dry_run = mac.ok(&[&args[..], &["--dry-run"]].concat());
    assert!(
        dry_run.starts_with("S-2: queued to start on mini · waits for S-1\n"),
        "{dry_run}"
    );
    assert_eq!(machines.show("S-2")["item"]["machine"], Value::Null);
    let queued = mac.ok(&args);
    assert!(
        queued.starts_with("S-2: queued to start on mini · waits for S-1\n"),
        "{queued}"
    );
    assert_eq!(machines.show("S-2")["item"]["machine"], "mini");
    let history = machines.history("S-3", "start_queued");
    assert_eq!(history, ["waits for S-1"]);
    machines.tick();
    assert!(machines.starts().is_empty());

    for status in ["in-progress", "review"] {
        mac.ok(&["item", "move", "S-1", status]);
    }
    let merged = machines.commit("one");
    let accepted = mac.ok(&["item", "move", "S-1", "done", "--force"]);
    for key in ["S-2", "S-3"] {
        let says = format!("{key}: its turn to be started; dispatched to mini");
        assert!(accepted.contains(&says), "{accepted}");
    }
    // No tab of this computer has anything to do with it.
    machines.tick();
    let starts = machines.starts();
    assert_eq!(starts.iter().map(key).collect::<Vec<_>>(), ["S-2", "S-3"]);
    assert!(
        starts
            .iter()
            .all(|it| payload(it)["base"]["commit"] == merged)
    );
    let short = git(&mac.path("demo"), &["rev-parse", "--short=7", "main"]);
    let history = machines.history("S-2", "dispatched");
    assert_eq!(history, [format!("to mini from main at {short}")]);
}

#[test]
fn an_item_waits_until_its_machine_is_back_and_nobody_has_to_do_anything() {
    let machines = with_limits("[facilitator]\nenabled = true\nstandup_at = \"\"");
    let Machines { hub, mac, .. } = &machines;
    hub.last_seen("mini", SignedDuration::from_mins(5));
    let queued = mac.run(&["item", "start", "S-1", "--queue"]);
    assert!(queued.status.success(), "{queued:?}");
    let says = "S-1: queued to start on mini · waits until it is online\n";
    assert!(
        String::from_utf8_lossy(&queued.stdout).starts_with(says),
        "{queued:?}"
    );
    let shown = &machines.show("S-1")["queued_start"];
    assert_eq!(
        (&shown["machine"], &shown["waits_until_online"]),
        (&json!("mini"), &json!(true))
    );
    let history = machines.history("S-1", "start_queued");
    assert_eq!(history, ["waits until mini is online"]);
    machines.tick();

    // The Facilitator has to see it twice, two minutes apart.
    hub.last_seen("mini", SignedDuration::from_mins(31));
    for _ in 0..4 {
        machines.tick();
        let earlier = Timestamp::now() - SignedDuration::from_mins(3);
        let age = "UPDATE facilitator_mark
                   SET value = substr(value, 1, instr(value, ' ')) || ?1
                   WHERE key = 'offline:mini' AND value NOT LIKE '% told'";
        machines
            .database()
            .execute(age, [earlier.to_string()])
            .expect("age");
    }
    let told = mac.notifications();
    assert_eq!(told.lines().count(), 1, "{told}");
    assert!(
        told.contains("mini, which is to start S-1, has been offline for 3"),
        "{told}"
    );
    assert_eq!(machines.waiting_for_the_human(), 0);
    assert!(machines.waits("S-1").is_some());
    assert!(machines.starts().is_empty());

    hub.last_seen("mini", SignedDuration::ZERO);
    machines.tick();
    assert_eq!(machines.keys(), ["S-1"]);
    assert_eq!(mac.notifications(), told);
}

/// There is room for one at a time, so each failure is followed by the next item.
#[test]
fn an_item_that_cannot_start_leaves_its_place_to_the_next_one() {
    let machines = with_limits("in_progress = 1");
    let Machines { hub, mac, .. } = &machines;
    mac.ok(&["item", "start", "S-1", "S-2", "S-3", "--queue"]);
    assert_eq!(machines.keys(), ["S-1"]);
    machines.pick_up();
    let reason = json!({ "reason": "no pnpm" });
    machines.answer_to(&machines.last_start(), "not_started", &reason);
    assert_eq!(machines.keys(), ["S-1", "S-2"]);
    machines.is_told("S-1", "on mini: no pnpm");
    machines.wait(2);
    machines.tick();
    assert_eq!(machines.keys(), ["S-1", "S-2", "S-3"]);
    machines.is_told("S-2", "mini did not pick it up within two minutes");
    machines.pick_up();
    hub.leave("demo", "mini");
    machines.wait(2);
    machines.tick();
    machines.is_told("S-3", "mini has left the board");
    // With the machine, the hub has forgotten all messages for it.
    assert!(machines.starts().is_empty(), "nobody tries again");
    assert_eq!(machines.waiting_for_the_human(), 3);
}

/// Waiting would never end for these. The items after them go on.
#[test]
fn an_item_whose_machine_is_gone_for_good_leaves_the_queue() {
    for (lose, why) in [
        (
            &(|machines: &Machines| machines.hub.leave("demo", "mini")) as &dyn Fn(&Machines),
            "mini has left the board",
        ),
        (
            &|machines| {
                machines.mac.ok(&["hub", "revoke", "mini"]);
            },
            "the hub does not know mini any more",
        ),
        (
            &|machines| {
                machines.mac.ok(&["boards", "unshare"]);
            },
            "the board is not shared with mini any more",
        ),
    ] {
        let machines = with_limits("in_progress = 1");
        let Machines { hub, mac, .. } = &machines;
        hub.last_seen("mini", SignedDuration::from_mins(5));
        // S-2 still waits for S-3, which nobody works on.
        mac.ok(&["item", "depend", "S-2", "--on", "S-3"]);
        mac.ok(&["item", "start", "S-1", "S-2", "--queue"]);
        machines.tick();
        assert!(machines.waits("S-1").is_some());
        lose(&machines);
        // The first step may hear of it only once it has dealt with the queue.
        machines.tick();
        machines.tick();
        machines.is_told("S-1", why);
        machines.is_told("S-2", why);
        assert_eq!(machines.history("S-1", "queued_start_failed"), [why]);
        assert_eq!(machines.waiting_for_the_human(), 2);
        assert!(machines.starts().is_empty());
    }
}

#[test]
fn an_item_that_no_machine_could_ever_get_is_not_queued() {
    let machines = with_limits("");
    let Machines { hub, mac, .. } = &machines;
    let refused = |args: &[&str], expected: &str| {
        let why = machines.refused(args);
        assert!(why.contains(expected), "{args:?}: {why}");
        assert!(machines.waits("S-1").is_none());
    };
    let queue = ["item", "start", "S-1", "S-2", "--queue"];
    hub.leave("demo", "mini");
    refused(
        &queue,
        "S-1, S-2 cannot be started on mini, which has not joined the board demo",
    );
    hub.join("demo", "mini");
    mac.ok(&["hub", "invite", "air"]);
    let on_air = [&queue[..], &["--on", "air"]].concat();
    refused(
        &on_air,
        "S-1, S-2 cannot be started on air: nobody has used its connection code",
    );
    let nowhere = [&queue[..], &["--on", "nowhere"]].concat();
    refused(&nowhere, "no machine named nowhere");
    let more = [&queue[..], &["--agent-arg=-x"]].concat();
    refused(&more, "--agent-arg is only for agents on this computer");
    assert_eq!(machines.show("S-1")["item"]["machine"], "mini");
    mac.ok(&["boards", "unshare"]);
    refused(&queue, "its board is not shared with other machines");
}

#[test]
fn a_start_can_be_called_off_until_the_agent_works_and_the_item_stays_assigned() {
    let machines = with_limits("in_progress = 1");
    let mac = &machines.mac;
    mac.ok(&["item", "start", "S-1", "S-2", "S-3", "--queue"]);
    let stays = |key: &str| {
        let shown = machines.show(key);
        assert_eq!(shown["item"]["status"], "ready");
        assert_eq!(shown["item"]["machine"], "mini");
        assert_eq!(shown["queued_start"], Value::Null);
        assert_eq!(shown["dispatch"], Value::Null);
    };
    let says = "S-3 is out of the start queue; it stays Ready and assigned to mini\n";
    assert_eq!(mac.ok(&["item", "unqueue", "S-3"]), says);
    stays("S-3");

    let first = machines.last_start();
    let left = json_of(&mac.ok(&["item", "unqueue", "S-1", "--json"]));
    assert_eq!(left, json!([{ "key": "S-1", "was_starting": true }]));
    stays("S-1");
    // S-2 gets its place, and `mini` hears what is over.
    machines.tick();
    assert_eq!(machines.keys(), ["S-1", "S-2"]);
    let stops = machines.hub.messages().into_iter();
    let stops: Vec<_> = stops.filter(|it| it.kind == "stop").collect();
    assert_eq!(stops.len(), 1);
    assert_eq!(payload(&stops[0])["dispatch"], first.id);
    machines.started(&first);
    stays("S-1");
    let why = machines.refused(&["item", "unqueue", "S-1"]);
    assert!(why.contains("S-1 is not in the start queue"), "{why}");

    // Once an agent works on it, it has to be taken back.
    let second = machines.last_start();
    machines.started(&second);
    let why = machines.refused(&["item", "unqueue", "S-2"]);
    assert!(why.contains("S-2 is not in the start queue"), "{why}");
    assert_eq!(machines.status("S-2"), "in_progress");
    mac.ok(&["item", "take-back", "S-2"]);
    mac.ok(&["item", "start", "S-1", "--queue"]);
    machines.tick();
    let third = machines.last_start();
    assert_eq!(key(&third), "S-1");
    assert_ne!(third.id, first.id);
    machines.started(&third);
    assert_eq!(machines.status("S-1"), "in_progress");
    assert_eq!(mac.notifications(), "");
}

/// Several processes find out at the same time that `mini` is back, and are killed at some point.
/// An item is in the queue or on its way, whatever happens.
#[test]
fn an_item_is_dispatched_once_whoever_moves_the_queue_on() {
    let machines = with_limits("");
    let Machines { hub, mac, .. } = &machines;
    let keys = ["S-1", "S-2", "S-3"];
    let is_dispatched = |key: &str| {
        let shown = machines.show(key);
        assert_eq!(shown["item"]["status"], "ready");
        assert_ne!(
            shown["queued_start"].is_object(),
            shown["dispatch"].is_object(),
            "{shown}"
        );
        shown["dispatch"].is_object()
    };
    let queue_all = || {
        hub.last_seen("mini", SignedDuration::from_mins(5));
        mac.ok(&[&["item", "start"], &keys[..], &["--queue"]].concat());
        assert!(!keys.iter().any(|key| is_dispatched(key)));
        hub.last_seen("mini", SignedDuration::ZERO);
    };
    let both = || [mac.start(&mac.job()), mac.command(&["sync"])].map(Process::start);

    queue_all();
    let mut some_were_left = 0;
    for requests in 1..=12 {
        let before = hub.requests().len();
        let mut processes = both();
        wait_until("under way", || {
            processes.iter_mut().all(Process::has_ended)
                || hub.requests().len() >= before + requests
        });
        drop(processes);
        let dispatched = keys.iter().filter(|key| is_dispatched(key)).count();
        some_were_left += usize::from(dispatched < keys.len());
        if dispatched == keys.len() {
            mac.ok(&[&["item", "unqueue"], &keys[..]].concat());
            queue_all();
        }
    }
    assert!(some_were_left > 0, "all of them were killed too late");

    let mut processes = [both(), both(), both()];
    wait_until("all of them have ended", || {
        processes.iter_mut().flatten().all(Process::has_ended)
    });
    for key in keys {
        assert!(is_dispatched(key));
        let dispatch = &machines.show(key)["dispatch"]["id"];
        let starts = machines.starts().into_iter();
        assert_eq!(starts.filter(|it| it.id == *dispatch).count(), 1);
        let calls_off = machines.history(key, "taken_back").len();
        assert_eq!(machines.history(key, "dispatched").len(), calls_off + 1);
    }
    assert_eq!(mac.notifications(), "");
}

/// It waits for nothing but the message that there is room again.
#[test]
fn the_live_connection_dispatches_the_next_item_within_seconds() {
    let machines = with_limits("in_progress = 1");
    let mac = &machines.mac;
    let _live = Process::start(mac.command(&["hub", "run"]));
    wait_until("connected", || {
        let status = json_of(&mac.ok(&["hub", "status", "--json"]));
        status["live_connection"]["state"] == "connected"
    });
    mac.ok(&["item", "start", "S-1", "S-2", "--queue"]);
    wait_until("dispatched", || machines.starts().len() == 1);
    mac.ok(&["item", "unqueue", "S-1"]);
    wait_until("the next one", || machines.keys() == ["S-1", "S-2"]);
}

/// `s` for items that have to wait, and what the board says about them until they are gone.
#[test]
fn the_board_queues_items_for_their_machines_and_dispatches_them() {
    let machines = with_limits("in_progress = 1");
    let Machines { hub, mac, .. } = &machines;
    machines.tick();
    mac.ok(&["item", "depend", "S-3", "--on", "S-1"]);
    let mut command = mac.command(&["board"]);
    command
        .env("TERM", "xterm-256color")
        .env("FAKE_HERDR_LOG", mac.path("herdr.log"));
    let mut board = Screen::show(command, mac.temp.path());
    board.wait_to_see("Ready (3)");
    board.send("l j j s");
    board.wait_to_see("S-1  starts now on mini");
    board.wait_to_see("S-2  waits until mini has room");
    board.wait_to_see("S-3  for mini, waits for S-1");
    board.send("\t\t\r");
    wait_until("dispatched", || machines.starts().len() == 1);
    board.wait_to_see("dispatched to mini: S-1");
    board.wait_to_see("next on mini");
    board.wait_to_see("starts after");

    // S-2 follows as soon as there is room, and S-1 is given up on the board.
    board.send("g");
    board.send("s");
    board.wait_to_see("Starting on another machine");
    board.send("c");
    board.wait_to_see("Cancel the start?");
    board.send("y");
    board.wait_to_see("S-1: start cancelled");
    machines.tick();
    assert_eq!(machines.keys(), ["S-1", "S-2"]);
    assert_eq!(machines.show("S-1")["item"]["machine"], "mini");
    assert_eq!(
        hub.messages().iter().filter(|it| it.kind == "stop").count(),
        1
    );
}
