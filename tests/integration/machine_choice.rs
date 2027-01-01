//! `item start --queue` for items that no human has given to a machine: with a priority in the
//! settings, the queue chooses one. The hub is a stand-in, and the tests say how the other
//! machines are.

use std::fs;

use jiff::SignedDuration;
use serde_json::{Value, json};

use crate::common::wait_until;
use crate::dispatching::{Machines, key};
use crate::live_connection::Process;
use crate::reports_from_machines::{keep_herdr_log, tab_commands};
use crate::screen::Screen;

const ONE_EACH: &str = "[wip_limits]\nin_progress = 1\n";
/// `air` comes first, then `mini`, and `mac` last, which is this computer.
pub const RANKED: &str = "[machines.air]\npriority = 1\n[machines.mini]\npriority = 2\n";

/// `air` has joined the board as well, so that there are three machines, all of them online.
/// There are as many Ready items, and none has a machine.
pub fn three_machines(items: usize, config: &str) -> Machines {
    let machines = Machines::new();
    let Machines { hub, mac, .. } = &machines;
    mac.ok(&["hub", "invite", "air"]);
    hub.join("demo", "air");
    hub.last_seen("air", SignedDuration::ZERO);
    for number in 4..=items {
        mac.ok(&["item", "new", "work"]);
        mac.ok(&["item", "move", &format!("S-{number}"), "ready"]);
    }
    set(&machines, config);
    machines.tick();
    machines
}

fn set(machines: &Machines, config: &str) {
    machines.mac.configure(&format!("enabled = true\n{config}"));
}

impl Machines {
    /// Queue the items, and return what the command says of each.
    pub fn queue(&self, keys: &[&str], more: &[&str]) -> Vec<Value> {
        let args = [&["item", "start"], keys, &["--queue", "--json"], more].concat();
        let said: Value = serde_json::from_str(&self.start_here(&args)).expect("json");
        match said {
            Value::Array(items) => items,
            single => vec![single],
        }
    }

    /// The items that were dispatched, each with the machine that has it.
    pub fn given_away(&self) -> Vec<String> {
        let starts = self.starts().into_iter().map(|it| key(&it));
        let with_machine = starts.map(|key| {
            let machine = &self.show(&key)["item"]["machine"];
            format!("{key} {}", machine.as_str().unwrap_or("-"))
        });
        with_machine.collect()
    }

    fn line(&self, key: &str, label: &str) -> Option<String> {
        let shown = self.mac.ok(&["item", "show", key]);
        let mut lines = shown.lines();
        let line = lines.find_map(|line| line.trim_start().strip_prefix(&format!("{label}:")))?;
        Some(line.trim().to_string())
    }
}

/// Where the item goes, or what it waits for.
fn outcome(said: &Value) -> String {
    let choice = match &said["queued_start"] {
        Value::Null => &said["machine_choice"],
        queued => &queued["machine_choice"],
    };
    let text = |value: &Value| value.as_str().map(str::to_string);
    text(&choice["now"])
        .or(text(&choice["waits_for"]))
        .unwrap_or_else(|| "no choice".to_string())
}

pub fn outcomes(said: &[Value]) -> Vec<String> {
    said.iter().map(outcome).collect()
}

#[test]
fn queued_items_go_to_the_machines_by_their_priority() {
    let machines = three_machines(6, &format!("{ONE_EACH}{RANKED}"));
    let Machines { hub, mac, .. } = &machines;
    let all = ["S-1", "S-2", "S-3", "S-4", "S-5", "S-6"];
    mac.ok(&["item", "depend", "S-6", "--on", "S-1"]);
    let said = machines.queue(&all, &[]);
    let expected = ["air", "mini", "mac", "room", "room", "room"];
    assert_eq!(outcomes(&said), expected);
    assert_eq!(said[0]["machine"], "air");
    assert_eq!(
        said[0]["machine_choice"],
        json!({ "now": "air", "waits_for": null })
    );
    assert!(
        said[2]["agent_name"].is_string(),
        "it starts here: {}",
        said[2]
    );
    let ahead: Vec<_> = said[3..]
        .iter()
        .map(|it| &it["queued_start"]["ahead"])
        .collect();
    assert_eq!(ahead, [0, 1, 2]);
    assert_eq!(machines.given_away(), ["S-1 air", "S-2 mini"]);
    for (key, machine) in [("S-1", "air"), ("S-2", "mini"), ("S-3", "mac")] {
        let chosen = machines.history(key, "machine_changed");
        assert_eq!(chosen, [format!("the start queue chose {machine}")]);
    }
    assert_eq!(machines.show("S-3")["item"]["machine"], "mac");
    assert_eq!(machines.status("S-3"), "in_progress");
    assert_eq!(
        machines.history("S-4", "start_queued"),
        ["for a machine that the queue chooses"]
    );
    assert_eq!(
        machines.line("S-4", "machine").as_deref(),
        Some("chosen by the queue")
    );
    let waits = "queued to start · waits until a machine has room, 1 ahead (claude)";
    assert_eq!(machines.line("S-5", "start").as_deref(), Some(waits));

    // The first in the queue gets each place that becomes free, wherever that is.
    mac.ok(&["item", "unqueue", "S-2"]);
    machines.tick();
    assert_eq!(machines.given_away(), ["S-1 air", "S-2 mini", "S-4 mini"]);
    // `air` would be the first choice. It is offline, and then it is back.
    hub.last_seen("air", SignedDuration::from_mins(5));
    machines.tick();
    mac.ok(&["item", "unqueue", "S-1"]);
    machines.tick();
    assert_eq!(machines.starts().len(), 3);
    hub.last_seen("air", SignedDuration::ZERO);
    machines.tick();
    assert_eq!(machines.given_away()[3..], ["S-5 air"]);
    // What was chosen stays: an item that was called off is still assigned.
    assert_eq!(machines.show("S-1")["item"]["machine"], "air");
    assert_eq!(mac.notifications(), "");
}

/// It is enough that one priority is written down, also the one that every machine has.
#[test]
fn machines_with_the_same_priority_get_equal_shares() {
    let machines = three_machines(6, "[machines.air]\npriority = 3\n");
    let all = ["S-1", "S-2", "S-3", "S-4", "S-5", "S-6"];
    let shown = machines
        .mac
        .ok(&["item", "start", "S-1", "S-2", "--queue", "--dry-run"]);
    assert!(
        shown.contains("machine: mac, chosen by the queue\n"),
        "{shown}"
    );
    assert!(
        shown.contains("machine: air, chosen by the queue\n"),
        "{shown}"
    );
    assert!(machines.starts().is_empty());

    let said = machines.queue(&all, &[]);
    assert_eq!(
        outcomes(&said),
        ["mac", "air", "mini", "mac", "air", "mini"]
    );
    assert_eq!(
        machines.given_away(),
        ["S-2 air", "S-3 mini", "S-5 air", "S-6 mini"]
    );
}

#[test]
fn an_item_waits_until_a_machine_that_gets_new_items_is_online() {
    // `mac` is excluded, `air` as well, although it comes first, and `vps` has not joined.
    let config = "[machines.air]\npriority = 1\nassign = false\n[machines.mac]\nassign = false\n\
                  [machines.vps]\npriority = 1\n";
    let machines = three_machines(3, config);
    let Machines { hub, mac, .. } = &machines;
    mac.ok(&["hub", "invite", "vps"]);
    hub.last_seen("vps", SignedDuration::ZERO);
    hub.last_seen("mini", SignedDuration::from_mins(5));
    mac.ok(&["item", "depend", "S-2", "--on", "S-1"]);
    let said = machines.queue(&["S-1", "S-2"], &[]);
    assert_eq!(outcomes(&said), ["online", "online"]);
    let waits = "queued to start · waits until a machine is online (claude)";
    assert_eq!(machines.line("S-1", "start").as_deref(), Some(waits));
    for _ in 0..2 {
        machines.tick();
        machines.mac.ok(&["sync"]);
    }
    assert!(machines.starts().is_empty());

    hub.last_seen("mini", SignedDuration::ZERO);
    machines.tick();
    assert_eq!(machines.given_away(), ["S-1 mini"]);
    // It still waits for S-1, and would go there as well.
    let chosen = machines.line("S-2", "machine");
    assert_eq!(chosen.as_deref(), Some("chosen by the queue, now mini"));
    let shown = machines.show("S-2");
    assert_eq!(
        shown["queued_start"]["machine_choice"],
        json!({ "now": "mini", "waits_for": null })
    );
    assert_eq!(shown["queued_start"].get("machine"), None);

    // Without any that could ever get the item, there is nothing to wait for.
    set(
        &machines,
        &format!("{config}[machines.mini]\nassign = false\n"),
    );
    let why = machines.refused(&["item", "start", "S-3", "--queue"]);
    assert!(
        why.contains("S-3 cannot be queued: no machine gets new items"),
        "{why}"
    );
    // The others wait on: that is no decision of the human about them.
    machines.tick();
    mac.ok(&["sync"]);
    let nobody = "queued to start · waits for S-1 (claude)";
    assert_eq!(machines.line("S-2", "start").as_deref(), Some(nobody));
    assert_eq!(mac.notifications(), "");
}

/// Everybody who can move the queue on does so in the same moment.
#[test]
fn an_item_starts_once_and_no_machine_gets_too_many_whoever_moves_the_queue_on() {
    let none = format!("[wip_limits]\nin_progress = 0\n{RANKED}");
    let machines = three_machines(5, &none);
    let mac = &machines.mac;
    keep_herdr_log(mac);
    let all = ["S-1", "S-2", "S-3", "S-4", "S-5"];
    assert_eq!(outcomes(&machines.queue(&all, &[])), ["room"; 5]);
    set(&machines, &format!("{ONE_EACH}{RANKED}"));

    let step = || Process::start(mac.start(&mac.job()));
    let sync = || Process::start(mac.command(&["sync"]));
    let mut processes = [step(), sync(), sync(), step(), sync(), sync()];
    wait_until("all of them have ended", || {
        processes.iter_mut().all(Process::has_ended)
    });
    machines.tick();
    mac.ok(&["sync"]);
    assert_eq!(machines.given_away(), ["S-1 air", "S-2 mini"]);
    let tabs = tab_commands(mac);
    assert_eq!(tabs.len(), 1, "{tabs:?}");
    assert!(tabs[0].contains("item start-queued S-3 "), "{tabs:?}");
    for (key, machine) in [("S-1", "air"), ("S-2", "mini"), ("S-3", "mac")] {
        let chosen = machines.history(key, "machine_changed");
        assert_eq!(chosen, [format!("the start queue chose {machine}")]);
    }
    let waiting = ["S-4", "S-5"].map(|key| machines.line(key, "machine"));
    assert_eq!(
        waiting,
        [(); 2].map(|()| Some("chosen by the queue".to_string()))
    );
}

#[test]
fn an_item_with_a_machine_goes_nowhere_else() {
    let machines = three_machines(3, &format!("{ONE_EACH}{RANKED}"));
    let Machines { hub, mac, .. } = &machines;
    mac.ok(&["item", "edit", "S-1", "--machine", "mini"]);
    hub.last_seen("mini", SignedDuration::from_mins(5));
    let said = machines.queue(&["S-1", "S-2", "S-3"], &[]);
    assert_eq!(said[0]["queued_start"].get("machine_choice"), None);
    assert_eq!(said[0]["queued_start"]["machine"], "mini");
    // S-1 holds up neither of them.
    assert_eq!(outcomes(&said[1..]), ["air", "mac"]);
    mac.ok(&["item", "unqueue", "S-2"]);
    machines.tick();
    mac.ok(&["sync"]);
    assert_eq!(machines.show("S-1")["item"]["machine"], "mini");
    assert_eq!(machines.given_away(), ["S-2 air"]);
    hub.last_seen("mini", SignedDuration::ZERO);
    machines.tick();
    assert_eq!(machines.given_away(), ["S-2 air", "S-1 mini"]);

    // This computer by its own name is a machine like any other.
    let on_mac = machines.queue(&["S-2"], &["--on", "mac"]);
    assert_eq!(outcomes(&on_mac), ["no choice"]);
    assert_eq!(machines.show("S-2")["item"]["machine"], "mac");
}

/// No settings, or a start without the queue: an item without a machine is for this computer.
#[test]
fn without_a_priority_or_without_the_queue_items_start_here() {
    let machines = three_machines(4, ONE_EACH);
    let mac = &machines.mac;
    let said = machines.queue(&["S-1", "S-2"], &[]);
    assert!(said[0]["agent_name"].is_string(), "{}", said[0]);
    assert_eq!(said[0].get("machine_choice"), None);
    assert_eq!(said[1]["queued_start"].get("machine_choice"), None);
    // It was queued to start here, so a priority that is written later changes nothing.
    set(&machines, &format!("{ONE_EACH}{RANKED}"));
    machines.tick();
    mac.ok(&["sync"]);
    let waits = "queued to start · next once In Progress has room (claude)";
    assert_eq!(machines.line("S-2", "start").as_deref(), Some(waits));
    assert_eq!(machines.line("S-2", "machine"), None);

    machines.start_here(&["item", "start", "S-3"]);
    assert_eq!(machines.status("S-3"), "in_progress");
    assert!(machines.starts().is_empty());
    assert_eq!(
        machines.history("S-3", "machine_changed"),
        ["started on mac"]
    );
}

/// Nobody has given them to a machine, and the queue has not chosen one.
#[test]
fn what_starts_on_the_main_machine_has_its_name_until_it_is_done() {
    let machines = three_machines(4, "");
    let mac = &machines.mac;
    let machine = |key: &str| {
        let says = machines.history(key, "machine_changed");
        (machines.show(key)["item"]["machine"].clone(), says)
    };
    let mut start = mac.command(&["item", "start", "S-1"]);
    let failed = start.env("HERDR_BIN_PATH", "/nowhere/herdr").output();
    assert!(!failed.expect("run").status.success());
    assert_eq!(machine("S-1"), (Value::Null, vec![]), "no agent");

    machines.start_here(&["item", "start", "S-1"]);
    machines.queue(&["S-2"], &[]);
    mac.ok(&["item", "move", "S-3", "in-progress"]);
    let here = (json!("mac"), vec!["started on mac".to_string()]);
    for key in ["S-1", "S-2", "S-3"] {
        assert_eq!(machines.status(key), "in_progress");
        assert_eq!(machine(key), here, "{key}");
        let shown = mac.ok(&["item", "show", key]);
        assert!(shown.contains(" · ▣ mac"), "{shown}");
    }
    assert_eq!(machine("S-4"), (Value::Null, vec![]), "nobody has begun");
    for status in ["review", "done", "in-progress"] {
        mac.ok(&["item", "move", "S-3", status]);
        assert_eq!(machine("S-3"), here, "{status}");
    }
    let listed = mac.ok(&["item", "list", "--machine", "mac", "--json"]);
    let listed: Value = serde_json::from_str(&listed).expect("json");
    assert_eq!(listed.as_array().map(Vec::len), Some(3), "{listed}");

    // It starts here again, unless the human has somebody else choose.
    mac.ok(&["item", "move", "S-3", "ready"]);
    let args = ["item", "start", "S-3", "--queue", "--dry-run"];
    let again = mac.ok(&args);
    assert!(!again.contains("chosen by the queue"), "{again}");
    let anywhere = mac.ok(&[&args[..], &["--anywhere"]].concat());
    assert!(anywhere.contains("chosen by the queue"), "{anywhere}");
    mac.ok(&["item", "edit", "S-3", "--clear-machine"]);
    assert_eq!(machine("S-3").0, Value::Null);

    // Without the others, the name says nothing.
    mac.ok(&["boards", "unshare"]);
    mac.ok(&["item", "move", "S-4", "in-progress"]);
    assert_eq!(machine("S-4"), (Value::Null, vec![]));
    // What is not finished goes on here, where the hub has given this computer a name before.
    mac.ok(&["hub", "disconnect"]);
    mac.ok(&["item", "move", "S-2", "ready"]);
    machines.start_here(&["item", "start", "S-2"]);
    assert_eq!(machine("S-2").0, Value::Null);
}

/// The queue has chosen this computer before, where the agent did not start. That says nothing about
/// the start after it.
#[test]
fn a_start_after_a_choice_that_failed_says_so_in_the_history() {
    let machines = three_machines(3, "");
    let mac = &machines.mac;
    let broken = mac.path("herdr.log.state").join("agents_broken");
    fs::create_dir_all(broken.parent().expect("a directory")).expect("create");
    fs::write(&broken, "").expect("break agents");
    for key in ["S-1", "S-2"] {
        let mut start = mac.command(&["item", "start", key, "--queue", "--anywhere"]);
        let failed = start.env("FAKE_HERDR_LOG", mac.path("herdr.log")).output();
        let said = String::from_utf8(failed.expect("run").stderr).expect("UTF-8");
        assert!(said.contains("agent did not boot"), "{said}");
        assert_eq!(machines.status(key), "ready");
        assert_eq!(machines.show(key)["item"]["machine"], Value::Null);
    }
    fs::remove_file(&broken).expect("repair agents");
    machines.start_here(&["item", "start", "S-1"]);
    mac.ok(&["item", "move", "S-2", "in-progress"]);
    for key in ["S-1", "S-2"] {
        assert_eq!(machines.show(key)["item"]["machine"], "mac");
        assert_eq!(
            machines.history(key, "machine_changed"),
            ["the start queue chose mac", "started on mac"]
        );
    }
}

/// S-1 was assigned before it started, S-2 after that, and S-3 never.
#[test]
fn an_item_that_was_started_here_can_be_assigned_to_this_computer() {
    let machines = three_machines(3, "");
    let mac = &machines.mac;
    let assign = |key: &str| mac.ok(&["item", "edit", key, "--machine", "mac"]);
    assign("S-1");
    for key in ["S-1", "S-2", "S-3"] {
        mac.ok(&["item", "move", key, "in-progress"]);
        mac.ok(&["item", "move", key, "ready"]);
    }
    assign("S-2");
    mac.ok(&["item", "edit", "S-3", "--title", "other work"]);
    let history = |key: &str| machines.history(key, "machine_changed");
    assert_eq!(history("S-2"), ["started on mac", "assigned to mac"]);
    assert_eq!(history("S-3"), ["started on mac"]);

    let given = [
        ("S-1", json!("mac")),
        ("S-2", json!("mac")),
        ("S-3", Value::Null),
    ];
    let backup = mac.path("backup.json");
    let backup = backup.to_str().expect("UTF-8");
    mac.ok(&["backup", "--out", backup]);
    mac.ok(&["restore", "--from", backup, "--as-slug", "other"]);
    for (key, machine) in &given {
        let copy = [
            "item",
            "transfer",
            key,
            "--to-board",
            "other",
            "--copy",
            "--json",
        ];
        let copy: Value = serde_json::from_str(&mac.ok(&copy)).expect("json");
        assert_eq!(&copy["item"]["machine"], machine, "{key}");
    }
    mac.ok(&["hub", "disconnect"]);
    for (key, machine) in &given {
        assert_eq!(&machines.show(key)["item"]["machine"], machine, "{key}");
    }
}

#[test]
fn the_queue_can_be_asked_to_choose_without_any_settings() {
    let machines = three_machines(4, "");
    let mac = &machines.mac;
    mac.ok(&["item", "edit", "S-1", "--machine", "mini"]);
    let args = ["item", "start", "S-1", "S-2", "--queue", "--anywhere"];
    let shown = mac.ok(&[&args[..], &["--dry-run"]].concat());
    assert!(
        shown.contains("machine: mac, chosen by the queue\n"),
        "{shown}"
    );
    assert!(
        shown.contains("machine: air, chosen by the queue\n"),
        "{shown}"
    );
    assert_eq!(machines.show("S-1")["item"]["machine"], "mini");
    assert_eq!(machines.show("S-2")["queued_start"], Value::Null);
    let said = machines.queue(&["S-1", "S-2"], &["--anywhere"]);
    assert_eq!(outcomes(&said), ["mac", "air"]);
    assert_eq!(machines.show("S-1")["item"]["machine"], "mac");
    assert_eq!(
        machines.history("S-1", "machine_changed")[1..],
        ["no longer assigned to mini", "the start queue chose mac"]
    );

    let refused = |args: &[&str], why: &str| {
        let said = machines.refused(args);
        assert!(said.contains(why), "{args:?}: {said}");
    };
    refused(&["item", "start", "S-3", "--anywhere"], "--queue");
    refused(
        &[
            "item",
            "start",
            "S-3",
            "--queue",
            "--anywhere",
            "--on",
            "mini",
        ],
        "cannot be used with",
    );
    refused(
        &[
            "item",
            "start",
            "S-3",
            "--queue",
            "--anywhere",
            "--agent-arg=-x",
        ],
        "the queue may choose another machine for S-3",
    );
    mac.ok(&["item", "unqueue", "S-2"]);
    mac.ok(&["boards", "unshare"]);
    refused(
        &["item", "start", "S-3", "--queue", "--anywhere"],
        "run `boards share` first",
    );
    mac.ok(&["hub", "disconnect"]);
    refused(
        &["item", "start", "S-3", "--queue", "--anywhere"],
        "this computer is not connected to a hub",
    );
}

/// Whoever queues the item cannot start any agent here, so another machine is chosen.
#[test]
fn this_computer_is_not_chosen_while_its_herdr_cannot_be_reached() {
    let machines = three_machines(3, "[machines.mac]\npriority = 1\n");
    let mac = &machines.mac;
    let said = |args: &[&str]| {
        let mut command = mac.command(args);
        let output = command.env("HERDR_BIN_PATH", "/nowhere/herdr").output();
        let output = output.expect("run");
        assert!(output.status.success(), "{output:?}");
        String::from_utf8(output.stdout).expect("UTF-8")
    };
    let sent = said(&["item", "start", "S-1", "--queue"]);
    assert!(
        sent.starts_with("dispatched S-1 to air, chosen by the queue;"),
        "{sent}"
    );
    assert_eq!(outcomes(&machines.queue(&["S-2"], &[])), ["mac"]);
}

/// The machine is chosen once. That its agent does not start is up to the human.
#[test]
fn an_item_that_does_not_start_on_the_chosen_machine_is_not_tried_on_another_one() {
    let machines = three_machines(3, &format!("{ONE_EACH}[machines.mini]\npriority = 1\n"));
    machines.queue(&["S-1", "S-2"], &[]);
    machines.pick_up();
    let first = machines.starts().remove(0);
    machines.answer_to(&first, "not_started", &json!({ "reason": "no pnpm" }));
    machines.is_told("S-1", "on mini: no pnpm");
    assert_eq!(machines.show("S-1")["item"]["machine"], "mini");
    machines.tick();
    let keys: Vec<_> = machines.starts().iter().map(key).collect();
    assert_eq!(keys, ["S-1"], "S-2 has started here");
    assert_eq!(machines.waiting_for_the_human(), 1);
}

/// `s` for items without a machine, in both languages, and what the board says until they start.
#[test]
fn the_board_says_that_the_queue_chooses_and_what_it_would_choose_now() {
    for (language, says) in [
        (
            "en",
            [
                "S-1  starts now on air · chosen by the queue",
                "S-2  waits for S-1 · chosen by the queue, now mini",
                "dispatched to mini: S-1",
                "▣ any machine",
                "chosen by the queue",
            ],
        ),
        (
            "zh",
            [
                "S-1  马上在 air 上启动 · 由队列选",
                "S-2  等 S-1 · 由队列选，现在会选 mini",
                "已派发给 mini：S-1",
                "▣ 由队列选",
                "排队等待启动 · 等 S-1",
            ],
        ),
    ] {
        let config = format!(
            "[wip_limits]\nin_progress = 1\n[machines.mac]\nassign = false\n{RANKED}\
             [ui]\nlocale = \"{language}\"\n"
        );
        let machines = three_machines(3, &config);
        let Machines { hub, mac, .. } = &machines;
        mac.ok(&["item", "depend", "S-2", "--on", "S-1"]);
        let mut command = mac.command(&["board"]);
        command
            .env("TERM", "xterm-256color")
            .env("FAKE_HERDR_LOG", mac.path("herdr.log"));
        let mut board = Screen::show(command, mac.temp.path());
        // The screen has a blank after each wide character.
        let squeeze = |text: &str| text.replace(' ', "");
        let wait_to_see = |board: &Screen, text: &str| {
            board.wait_until(text, |shown| squeeze(shown).contains(&squeeze(text)));
        };
        wait_to_see(&board, "(3)");
        board.send("l j s");
        for text in &says[..2] {
            wait_to_see(&board, text);
        }
        // The form only knows what the hub said last. The one that it names is gone by now.
        hub.last_seen("air", SignedDuration::from_mins(5));
        board.send("\t\t\r");
        for text in &says[2..4] {
            wait_to_see(&board, text);
        }
        board.send("j\r");
        wait_to_see(&board, says[4]);
        assert_eq!(machines.given_away(), ["S-1 mini"]);
    }
}
