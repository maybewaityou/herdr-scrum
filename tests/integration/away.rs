//! Machines that are taken out or not there, and what becomes of the items that they have. The
//! main machine `mac` and `mini`, where the agents are at work, are two computers as in
//! [`crate::reports_from_machines`]. `air` is only known to the stand-in for the hub, and the
//! tests read what it is told.

use std::fs;
use std::path::Path;

use jiff::{SignedDuration, Timestamp};
use serde_json::{Value, json};

use crate::auto_review::succeeded;
use crate::common::*;
use crate::dispatching::payload;
use crate::messages::signed;
use crate::progress_from_machines::minutes_pass;
use crate::reports_from_machines::*;
use crate::test_dispatch::{AGENT, PANE};
use crate::test_hub::Message;
use crate::watch::Home;

/// This computer starts no items itself, so that the tests see all of them on their way.
pub const NOT_HERE: &str = "[machines.mac]\nassign = false\n[machines.mini]\npriority = 1\n";

/// S-1 and more are at work at `mini`, and `air` is there as well.
pub fn three(items: usize, config: &str) -> Machines {
    let machines = Machines::new(items, config);
    list_agent(&machines.mini.path("herdr.log"), AGENT, PANE, "working");
    machines.mac.ok(&["hub", "invite", "air"]);
    machines.hub.join("demo", "air");
    machines.hub.last_seen("air", SignedDuration::ZERO);
    machines.pass_on();
    machines
}

impl Machines {
    /// What `air` was told to start, in this order.
    pub fn at_air(&self) -> Vec<Message> {
        let air = self.hub.machine_id("air");
        let messages = self.hub.messages().into_iter();
        let starts = messages.filter(|it| it.kind == "start" && it.to == air);
        starts.collect()
    }

    pub fn keys_at_air(&self) -> Vec<String> {
        let starts = self.at_air();
        let keys = starts.iter().map(crate::dispatching::key);
        keys.collect()
    }

    pub fn mac_goes_on(&self) {
        succeeded(self.mac.tick());
    }

    /// `mini` has not been heard from for that long, and `mac` has seen that for itself.
    fn mini_is_offline_for(&self, minutes: i64) {
        self.hub
            .last_seen("mini", SignedDuration::from_mins(minutes));
        self.mac.ok(&["hub", "status"]);
        self.absence_is(minutes, minutes);
    }

    /// What `mac` knows about it: it is gone for so many minutes, and has been watched for so many.
    fn absence_is(&self, since: i64, noticed: i64) {
        let ago = |minutes| (Timestamp::now() - SignedDuration::from_mins(minutes)).to_string();
        let update = "UPDATE machine SET absent_since = ?1, absence_noticed_at = ?2
                      WHERE name = 'mini'";
        let changed = database(&self.mac).execute(update, [ago(since), ago(noticed)]);
        assert_eq!(changed.expect("minutes pass"), 1);
    }

    /// The queue chose `mini` for this item.
    fn was_chosen(&self, at: usize) {
        let update = "UPDATE dispatch SET is_chosen = 1
                      WHERE item_id = (SELECT id FROM item WHERE key = ?1)";
        let changed = database(&self.mac).execute(update, [key(at)]);
        assert_eq!(changed.expect("chosen"), 1);
    }

    /// The desktop notifications about hand-overs.
    pub fn told(&self) -> Vec<String> {
        let told = self.mac.notifications();
        let told = told
            .lines()
            .filter(|line| line.contains("handed over from"));
        told.map(str::to_string).collect()
    }

    /// The agent reports `commit`, which gets into Review on `mac`.
    pub fn is_reported(&self, at: usize) -> String {
        let commit = self.commit(at, "done");
        succeeded(self.report(at));
        self.pass_on();
        let take_in = self.take_ins().pop().expect("a tab that takes it in");
        run_tab(&self.mac, &take_in);
        assert_eq!(
            (status(&self.mac, at), self.on_mac(at)),
            ("review".to_string(), commit.clone())
        );
        commit
    }

    /// Both go on until `mac` has saved some work on S-1. `mini` looks at it every half a minute,
    /// and has perhaps just done so.
    pub fn save_the_first(&self) {
        wait_until("the work is saved", || {
            minutes_pass(&self.mini);
            self.pass_on();
            show(&self.mac, 1)["saved_progress"].is_object()
        });
    }

    pub fn work_at_mini(&self, at: usize, commit: &str, draft: &str) -> String {
        let commit = self.commit(at, commit);
        fs::write(self.worktree(at).join("draft"), draft).expect("write");
        commit
    }
}

fn machine(home: &Home, name: &str) -> Value {
    let status = home.ok(&["hub", "status", "--json"]);
    let status: Value = serde_json::from_str(&status).expect("json");
    let mut machines = status["machines"].as_array().expect("machines").iter();
    let machine = machines.find(|machine| machine["name"] == name);
    machine.expect("the machine").clone()
}

pub fn json_of(home: &Home, args: &[&str]) -> Value {
    serde_json::from_str(&home.ok(args)).expect("json")
}

fn is_ready_without_a_machine(mac: &Home, at: usize) {
    let item = &show(mac, at)["item"];
    assert_eq!(
        (&item["status"], &item["machine"]),
        (&json!("ready"), &Value::Null)
    );
}

#[test]
fn what_a_machine_has_begun_goes_on_elsewhere_when_it_is_taken_out() {
    let machines = three(3, NOT_HERE);
    let Machines { mac, .. } = &machines;
    machines.work_at_mini(1, "one", "half");
    machines.save_the_first();
    // It goes on until `mini` hears of it.
    let second = machines.work_at_mini(1, "two", "nearly");
    let reported = machines.is_reported(2);
    // S-4 is to start at `mini` later, and S-5 anywhere.
    for at in [4, 5] {
        mac.ok(&["item", "new", "work"]);
        mac.ok(&["item", "move", &key(at), "ready"]);
        mac.ok(&["item", "depend", &key(at), "--on", "S-2"]);
    }
    mac.ok(&["item", "start", "S-4", "--on", "mini", "--queue"]);
    mac.ok(&["item", "start", "S-5", "--anywhere", "--queue"]);

    // First it says what becomes of the items.
    let why = refused(mac.run(&["hub", "away", "mini"]));
    for part in [
        "These go on at another machine, which the start queue chooses. mini is asked for what \
         is not saved here yet, which takes two minutes at most:\n",
        "  S-1 · In Progress · saved as of ",
        "  S-3 · In Progress · nothing saved so far\n",
        "In Review, and stay there: S-2. If one is returned in the meantime, another machine \
         does the rework.\n",
        "Assigned to mini in the start queue, and wait until it is back: S-4.\n",
        "mini stays as it is: confirm it in a terminal, or pass --yes",
    ] {
        assert!(why.contains(part), "no {part:?} in {why}");
    }
    assert_eq!(status(mac, 1), "in_progress");
    assert_eq!(machine(mac, "mini")["away"], Value::Null);

    let sent = json_of(mac, &["hub", "away", "mini", "--yes", "--json"]);
    assert_eq!(sent["handed_over"], json!(["S-1", "S-3"]));
    assert_eq!(
        (&sent["in_review"], &sent["waiting_for_it"]),
        (&json!(["S-2"]), &json!(["S-4"]))
    );
    assert_eq!(sent["away"]["keep"], false);
    // They wait for what `mini` has done last, and `mac` alone does not start them.
    machines.mac_goes_on();
    for at in [1, 3] {
        is_ready_without_a_machine(mac, at);
        assert_eq!(show(mac, at)["queued_start"]["awaits_work_from"], "mini");
    }
    let shown = mac.ok(&["item", "show", "S-1"]);
    assert!(
        shown.contains("queued to start · waits for the last work from mini"),
        "{shown}"
    );
    assert_eq!(machines.keys_at_air(), [""; 0]);

    wait_until("the work goes on", || {
        machines.pass_on();
        machines.keys_at_air().len() == 2
    });
    let starts = machines.at_air();
    // The one whose last work came first is the first.
    let first = starts
        .iter()
        .find(|it| crate::dispatching::key(it) == "S-1");
    let sent = payload(first.expect("S-1"));
    assert_eq!(sent["agent"], "claude");
    assert_eq!(sent["continue"]["commit"], second);
    let changes = sent["continue"]["changes"].as_str().expect("changes");
    let draft = git(&mac.path("demo"), &["show", &format!("{changes}:draft")]);
    assert_eq!(draft, "nearly");
    assert_eq!(show(mac, 1)["item"]["machine"], "air");

    // The history and the human hear of it once.
    let taken = "taken back from mini, which is away; it goes on elsewhere";
    assert_eq!(events(mac, 1, "taken_back"), [taken]);
    let went = events(mac, 1, "handed_over");
    assert_eq!(went.len(), 1, "{went:?}");
    assert!(
        went[0].starts_with("from mini to air, with the work as of "),
        "{went:?}"
    );
    machines.mac_goes_on();
    let told = machines.told();
    let [told] = &told[..] else {
        panic!("{told:?}");
    };
    assert!(
        told.contains("|handed over from mini: S-1 to air (work as of "),
        "{told}"
    );
    assert!(told.contains("S-3 to air ("), "{told}");

    // What is in Review stays, and nothing new gets there.
    assert_eq!(
        (status(mac, 2), machines.on_mac(2)),
        ("review".to_string(), reported)
    );
    mac.ok(&["item", "undepend", "S-4", "--on", "S-2"]);
    mac.ok(&["item", "undepend", "S-5", "--on", "S-2"]);
    wait_until("S-5 is on its way", || {
        machines.mac_goes_on();
        machines.keys_at_air().contains(&key(5))
    });
    let shown = mac.ok(&["item", "show", "S-4"]);
    assert!(
        shown.contains("queued to start on mini · waits until it is back"),
        "{shown}"
    );
    mac.ok(&["item", "new", "work"]);
    mac.ok(&["item", "move", "S-6", "ready"]);
    // The machine has just gone: the refusal counts seconds, not `0m`.
    let away_in_seconds = |why: &str| {
        why.split("has been away for ").skip(1).any(|rest| {
            let digits = rest
                .chars()
                .take_while(|it| it.is_ascii_digit())
                .collect::<String>();
            !digits.is_empty()
                && rest[digits.len()..].starts_with('s')
                && digits.parse::<u64>().is_ok_and(|it| it < 60)
        })
    };
    let why = refused(mac.run(&["item", "edit", "S-6", "--machine", "mini"]));
    assert!(
        why.contains("and gets no new items; `hub back mini` says that it is back"),
        "{why}"
    );
    assert!(away_in_seconds(&why), "{why}");
    let why = refused(mac.run(&["item", "start", "S-6", "--on", "mini"]));
    assert!(
        why.contains("mini, which has been away for ") || why.contains("gets no new items"),
        "{why}"
    );
    assert!(away_in_seconds(&why), "{why}");

    // It is seen, also by programs.
    let text = mac.ok(&["hub", "status"]);
    assert!(text.contains("away since "), "{text}");
    assert!(
        text.contains(": it gets no items until `herdr-scrum hub back mini`"),
        "{text}"
    );
    let there = machine(mac, "mini");
    assert_eq!(there["away"]["keep"], false);
    assert!(there["away"]["since"].is_string(), "{there}");
    assert_eq!(machine(mac, "air")["away"], Value::Null);

    // And back.
    let said = mac.ok(&["hub", "back", "mini"]);
    assert_eq!(said, "mini is back and gets items again\n");
    assert_eq!(mac.ok(&["hub", "back", "mini"]), "mini was not away\n");
    assert_eq!(machine(mac, "mini")["away"], Value::Null);
    wait_until("S-4 starts there", || {
        machines.mac_goes_on();
        show(mac, 4)["dispatch"]["machine"] == "mini"
    });
    let started = json_of(
        mac,
        &["item", "start", "S-6", "--anywhere", "--queue", "--json"],
    );
    assert_eq!(started["machine"], "mini", "{started}");
    assert!(!mac.ok(&["hub", "status"]).contains("back since "));
    assert_eq!(machine(mac, "mini")["back_since"], Value::Null);
}

/// Without another machine it is this computer that goes on.
#[test]
fn an_item_can_go_on_at_the_main_machine() {
    let machines = Machines::new(1, "");
    let Machines { mac, mini, .. } = &machines;
    list_agent(&mini.path("herdr.log"), AGENT, PANE, "working");
    let commit = machines.work_at_mini(1, "one", "half");
    machines.save_the_first();
    let said = mac.ok(&["hub", "away", "mini", "--yes"]);
    assert!(
        said.contains("on their way to another machine: S-1\n"),
        "{said}"
    );
    let starts = |command: &String| command.contains(" item start-queued ");
    wait_until("its turn comes here", || {
        machines.pass_on();
        tab_commands(mac).iter().any(starts)
    });
    run_last_tab(mac);
    assert_eq!(status(mac, 1), "in_progress");
    let shown = show(mac, 1);
    assert_eq!(
        (&shown["item"]["machine"], &shown["dispatch"]),
        (&json!("mac"), &Value::Null)
    );
    let worktrees = git(&mac.path("demo"), &["worktree", "list", "--porcelain"]);
    let on_branch = format!("branch refs/heads/{}", branch(1));
    let of_item = worktrees.split("\n\n").find(|it| it.contains(&on_branch));
    let first = of_item.and_then(|it| it.lines().next());
    let worktree = first.and_then(|it| it.strip_prefix("worktree "));
    let worktree = Path::new(worktree.unwrap_or_else(|| panic!("a worktree: {worktrees}")));
    assert_eq!(git(worktree, &["rev-parse", "HEAD"]), commit);
    let draft = fs::read_to_string(worktree.join("draft"));
    assert_eq!(draft.expect("what was not committed"), "half");
    let went = events(mac, 1, "handed_over");
    assert_eq!(went.len(), 1, "{went:?}");
    assert!(
        went[0].starts_with("from mini to mac, with the work as of "),
        "{went:?}"
    );
    machines.pass_on();
    assert_eq!(machines.told().len(), 1);
}

/// The lid is closed already.
#[test]
fn a_machine_that_is_offline_can_be_taken_out_as_well() {
    let machines = three(1, NOT_HERE);
    let Machines { mac, mini, .. } = &machines;
    let first = machines.work_at_mini(1, "one", "half");
    machines.save_the_first();
    let late = machines.work_at_mini(1, "two", "nearly");
    machines.mini_is_offline_for(3);

    let why = refused(mac.run(&["hub", "away", "mini"]));
    let part = "with what is saved here. Whatever else was done stays on mini:\n";
    assert!(why.contains(part), "{why}");
    mac.ok(&["hub", "away", "mini", "--yes"]);
    machines.mac_goes_on();
    let starts = machines.at_air();
    assert_eq!(starts.len(), 1, "nothing is waited for: {starts:?}");
    assert_eq!(payload(&starts[0])["continue"]["commit"], first);

    // Now it hears of that. Its agent is stopped, and its work stays with it.
    let before = show(mac, 1);
    let messages = machines.has_sent("progress");
    wait_until("mini says what it has done last", || {
        succeeded(mini.tick());
        machines.has_sent("progress") > messages
    });
    machines.mac_goes_on();
    assert_eq!(machines.on_mac(1), first);
    assert_eq!(show(mac, 1)["dispatch"], before["dispatch"]);
    assert_eq!(git(&machines.worktree(1), &["rev-parse", "HEAD"]), late);
    let draft = fs::read_to_string(machines.worktree(1).join("draft"));
    assert_eq!(draft.expect("the worktree"), "nearly");
    assert_eq!(machines.told().len(), 1);
    assert_eq!(machines.at_air().len(), 1);
}

#[test]
fn a_machine_can_finish_what_it_has_before_it_goes() {
    let machines = three(2, NOT_HERE);
    let Machines { mac, .. } = &machines;
    // Nothing is taken from it, so nobody has to say yes.
    let said = mac.run(&["hub", "away", "mini", "--keep"]);
    assert!(said.status.success(), "{said:?}");
    let shown = String::from_utf8(said.stderr).expect("UTF-8");
    assert!(
        shown.contains("These stay on mini and are finished there:\n  S-1 "),
        "{shown}"
    );
    machines.mac_goes_on();
    assert_eq!(status(mac, 1), "in_progress");
    assert_eq!(show(mac, 1)["dispatch"]["machine"], "mini");
    assert_eq!(machine(mac, "mini")["away"]["keep"], true);
    let text = mac.ok(&["hub", "status"]);
    assert!(
        text.contains(
            "it finishes what it has and gets no new items until `herdr-scrum hub back mini`"
        ),
        "{text}"
    );
    mac.ok(&["item", "new", "work"]);
    mac.ok(&["item", "move", "S-3", "ready"]);
    mac.ok(&["item", "start", "S-3", "--anywhere", "--queue"]);
    assert_eq!(machines.keys_at_air(), ["S-3"]);

    // It has done that, and gets the Rework as well.
    machines.is_reported(1);
    mac.ok(&["item", "rework", "S-1", "no tests"]);
    assert_eq!(show(mac, 1)["item"]["machine"], "mini");
    assert_eq!(machines.told(), [""; 0]);

    // The human has thought again.
    mac.ok(&["hub", "away", "mini", "--yes"]);
    assert_eq!(show(mac, 2)["queued_start"]["awaits_work_from"], "mini");
}

#[test]
fn a_rework_goes_to_another_machine_while_the_first_one_is_away() {
    let machines = three(1, NOT_HERE);
    let Machines { mac, .. } = &machines;
    let commit = machines.is_reported(1);
    // Nothing goes on elsewhere now, so nobody has to say yes.
    mac.ok(&["hub", "away", "mini"]);
    machines.mac_goes_on();
    assert_eq!(
        (status(mac, 1), machines.at_air().len()),
        ("review".to_string(), 0)
    );

    let said = mac.ok(&["item", "rework", "S-1", "the tests are missing"]);
    let expected = "S-1 is Ready again and first in the start queue: mini is away, so another \
                    machine gets the reason and goes on with it";
    assert!(said.contains(expected), "{said}");
    machines.mac_goes_on();
    let starts = machines.at_air();
    assert_eq!(starts.len(), 1, "{starts:?}");
    let sent = payload(&starts[0]);
    assert_eq!(sent["continue"]["commit"], commit);
    let description = sent["item"]["description"].as_str().expect("the reason");
    assert!(
        description.contains("the tests are missing"),
        "{description}"
    );
    let went = events(mac, 1, "handed_over");
    assert_eq!(went.len(), 1, "{went:?}");
    assert!(
        went[0].starts_with("from mini to air, with the work as of "),
        "{went:?}"
    );
    machines.mac_goes_on();
    assert_eq!(machines.told().len(), 1);
}

/// It would only leave the one place where somebody is at work on it.
#[test]
fn what_is_too_hard_for_the_others_stays_with_the_machine_that_leaves() {
    let config = format!(
        "{NOT_HERE}hand_over_after_mins = 20\n[machines.air]\nmax_difficulty = \"medium\"\n"
    );
    let machines = three(3, &config);
    let Machines { mac, .. } = &machines;
    for at in [1, 3] {
        mac.ok(&["item", "edit", &key(at), "--difficulty", "hard"]);
    }
    machines.is_reported(3);
    for at in [1, 2] {
        machines.was_chosen(at);
    }

    // By itself, only the other one goes on elsewhere.
    machines.mini_is_offline_for(31);
    machines.mac_goes_on();
    assert_eq!(machines.keys_at_air(), ["S-2"]);
    assert_eq!(status(mac, 1), "in_progress");
    machines.mac_goes_on();
    let told = machines.told();
    let [told] = &told[..] else {
        panic!("{told:?}");
    };
    assert!(
        told.ends_with("; S-1 stays there, because no other machine takes items this hard"),
        "{told}"
    );

    // Nor does it when the human sends the machine away. Nobody has to say yes to that.
    let said = mac.run(&["hub", "away", "mini"]);
    assert!(said.status.success(), "{said:?}");
    let shown = String::from_utf8(said.stderr).expect("UTF-8");
    for expected in [
        "These stay on mini and are finished there, because no other machine takes items this \
         hard:\n  S-1 ",
        "In Review, and stay there: S-3. If one is returned in the meantime, it goes back to mini, \
         because no other machine could do the rework.",
    ] {
        assert!(shown.contains(expected), "no {expected:?}: {shown}");
    }
    let done = json_of(mac, &["hub", "away", "mini", "--json"]);
    assert_eq!(
        (&done["handed_over"], &done["staying"]),
        (&json!([]), &json!(["S-1"]))
    );
    machines.mac_goes_on();
    assert_eq!(status(mac, 1), "in_progress");
    assert_eq!(show(mac, 1)["dispatch"]["machine"], "mini");
    mac.ok(&["item", "rework", "S-3", "the tests are missing"]);
    machines.mac_goes_on();
    assert_eq!(show(mac, 3)["dispatch"]["machine"], "mini");
    assert_eq!(machines.keys_at_air(), ["S-2"]);
}

#[test]
fn work_of_the_queue_goes_on_elsewhere_once_a_machine_is_offline_for_too_long() {
    let machines = three(2, &format!("{NOT_HERE}hand_over_after_mins = 20\n"));
    let Machines { mac, .. } = &machines;
    let first = machines.work_at_mini(1, "one", "half");
    machines.save_the_first();
    machines.was_chosen(1);

    // It is there, and then not for long enough yet.
    machines.mac_goes_on();
    machines.mini_is_offline_for(19);
    machines.mac_goes_on();
    assert_eq!(machines.at_air().len(), 0);
    // The hub itself was gone: everybody seems to have been offline for hours.
    machines
        .hub
        .last_seen("mini", SignedDuration::from_mins(300));
    machines.absence_is(300, 1);
    machines.mac_goes_on();
    assert_eq!(machines.at_air().len(), 0);
    assert_eq!(status(mac, 1), "in_progress");

    machines.mini_is_offline_for(21);
    machines.mac_goes_on();
    let starts = machines.at_air();
    assert_eq!(starts.len(), 1, "{starts:?}");
    assert_eq!(payload(&starts[0])["continue"]["commit"], first);
    let taken = events(mac, 1, "taken_back");
    let why = "taken back from mini, which has been offline for 21m; it goes on elsewhere";
    assert_eq!(taken, [why]);
    // The human has given it S-2 themselves.
    assert_eq!(show(mac, 2)["dispatch"]["machine"], "mini");
    machines.mac_goes_on();
    let told = machines.told();
    let [told] = &told[..] else {
        panic!("{told:?}");
    };
    assert!(
        told.ends_with("; S-2 stays there, because you have chosen that machine"),
        "{told}"
    );

    // It wakes up for a moment. The queue does not choose it yet, although it comes first.
    machines.hub.last_seen("mini", SignedDuration::ZERO);
    mac.ok(&["item", "new", "work"]);
    mac.ok(&["item", "move", "S-3", "ready"]);
    machines.mac_goes_on();
    let started = json_of(
        mac,
        &["item", "start", "S-3", "--anywhere", "--queue", "--json"],
    );
    assert_eq!(started["machine"], "air", "{started}");
    let text = mac.ok(&["hub", "status"]);
    for expected in [
        "hands over after 20m",
        "back since ",
        ": the queue chooses it again after 5 minutes online",
    ] {
        assert!(text.contains(expected), "no {expected:?}: {text}");
    }
    assert!(machine(mac, "mini")["back_since"].is_string());
    // After five minutes it does.
    let back = "UPDATE machine SET back_since = ?1 WHERE name = 'mini' AND back_since IS NOT NULL";
    let since = Timestamp::now() - SignedDuration::from_mins(6);
    assert_eq!(
        database(mac)
            .execute(back, [since.to_string()])
            .expect("minutes pass"),
        1
    );
    mac.ok(&["hub", "status"]);
    mac.ok(&["item", "new", "work"]);
    mac.ok(&["item", "move", "S-4", "ready"]);
    let started = json_of(
        mac,
        &["item", "start", "S-4", "--anywhere", "--queue", "--json"],
    );
    assert_eq!(started["machine"], "mini", "{started}");
}

#[test]
fn without_the_setting_an_item_waits_for_its_machine() {
    let machines = three(1, NOT_HERE);
    let Machines { mac, .. } = &machines;
    machines.was_chosen(1);
    machines.mini_is_offline_for(600);
    machines.mac_goes_on();
    machines.mac_goes_on();
    assert_eq!(status(mac, 1), "in_progress");
    assert_eq!(show(mac, 1)["dispatch"]["machine"], "mini");
    assert_eq!((machines.at_air().len(), machines.told().len()), (0, 0));
    // And if there is nobody else, it waits in any case.
    let config = "enabled = true\n[machines.mac]\nassign = false\n[machines.air]\nassign = false\n\
                  [machines.mini]\nhand_over_after_mins = 20\n";
    mac.configure(config);
    machines.mac_goes_on();
    assert_eq!(status(mac, 1), "in_progress");
}

/// An older version there has never heard of going on with something.
#[test]
fn an_item_whose_next_machine_is_too_old_is_up_to_the_human() {
    let machines = three(1, NOT_HERE);
    let Machines { hub, mac, .. } = &machines;
    machines.work_at_mini(1, "one", "half");
    machines.save_the_first();
    machines.mini_is_offline_for(3);
    mac.ok(&["hub", "away", "mini", "--yes"]);
    machines.mac_goes_on();
    let starts = machines.at_air();
    let [start] = &starts[..] else {
        panic!("{starts:?}");
    };
    let air = hub.machine_id("air");
    hub.change_messages(|it| it.is_taken |= it.to == air);
    let answer = json!({
        "format": 1, "key": "S-1", "dispatch": start.id, "message": start.id,
        "program_version": "0.3.0",
    });
    let id = "6f1f7c1e-0000-4000-8000-000000000001";
    let answer = signed(
        hub,
        mac,
        ("air", "mac"),
        id,
        "not_understood",
        &answer,
        None,
    );
    hub.put_message(answer);
    machines.mac_goes_on();
    assert_eq!(status(mac, 1), "ready");
    let failed = events(mac, 1, "dispatch_failed");
    assert_eq!(
        failed,
        ["air does not understand it; update `herdr-scrum` there"]
    );
    let told = mac.notifications();
    assert!(
        told.contains("air does not understand it; update `herdr-scrum` there"),
        "{told}"
    );
}
