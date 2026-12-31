//! After a merge that has failed, the agent at another machine has to merge the newest Base
//! Branch. The commits of that come with a message of their own, `base`, which can arrive before
//! or after the `rework`. As in [`crate::rework_elsewhere`], each of the two computers has a clone
//! and a Herdr of its own.

use serde_json::{Value, json};

use crate::auto_review::succeeded;
use crate::common::*;
use crate::joined_boards::LiveConnection;
use crate::reports_from_machines::*;
use crate::rework_elsewhere::AUTOMATIC;
use crate::test_dispatch::AGENT;
use crate::test_hub::Fault;

const HUB_MAIN: &str = "refs/remotes/hub/main";

/// Which agent does the Rework.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Agent {
    IsThere,
    IsNew,
}

use Agent::{IsNew, IsThere};

/// S-1 is in Review on `mac` with the work of `mini`, which has joined the board and has its Base
/// Branch.
fn in_review(agent: Agent) -> Machines {
    let (machines, _) = Machines::in_review(AUTOMATIC, "work");
    // `mac` has to be there for that.
    let live = LiveConnection::of(&machines.mac);
    machines.mini.ok(&["boards", "join"]);
    drop(live);
    machines.pass_on();
    has_base_branch(&machines, &machines.base());
    // `mac` hears of that.
    machines.pass_on();
    if agent == IsNew {
        machines.agent_has_exited();
    }
    machines
}

/// `mini` gets the message `base`, and a process of its own brings the branch there.
fn has_base_branch(machines: &Machines, commit: &str) {
    succeeded(machines.mini.tick());
    wait_until("mini has the base branch", || {
        base_there(machines) == commit
    });
}

fn base_there(machines: &Machines) -> String {
    let show = ["for-each-ref", "--format=%(objectname)", HUB_MAIN];
    git(&machines.mini.path("demo"), &show)
}

/// Where S-1 is on the own board of `mini`. Commands there show the board of `mac`.
fn status_there(machines: &Machines) -> String {
    let status = "SELECT status FROM item WHERE key = 'S-1'";
    let status = database(&machines.mini).query_row(status, [], |row| row.get(0));
    status.expect("the item")
}

/// How often any agent on `mini` got the reason `why`.
fn told(machines: &Machines, why: &str) -> usize {
    // A new one can have the name of the one that has exited.
    let mut agents = machines.started_there();
    agents.push(AGENT.to_string());
    agents.sort();
    agents.dedup();
    let told = agents.iter().flat_map(|agent| machines.told_there(agent));
    told.filter(|told| told.contains(why)).count()
}

/// Exactly one agent has the reason, and what it has to merge has `newest` in it.
fn can_merge(machines: &Machines, agent: Agent, newest: &str) {
    assert_eq!(told(machines, "it does not fit to other"), 1);
    assert_eq!(
        machines.started_there().len(),
        usize::from(agent == IsNew),
        "{agent:?}"
    );
    assert_eq!(base_there(machines), newest);
    let name = machines.started_there().pop();
    let brief = machines.told_there(name.as_deref().unwrap_or(AGENT));
    let brief = brief.last().expect("a brief");
    assert_eq!(brief.matches("`git merge hub/main`").count(), 1, "{brief}");
}

/// Nothing that comes later has anybody begin once more.
fn goes_on(machines: &Machines, agent: Agent, newest: &str) {
    for _ in 0..2 {
        machines.pass_on();
    }
    succeeded(machines.mini.tick());
    machines.mini_is_done_with_it();
    can_merge(machines, agent, newest);
    assert_eq!(status(&machines.mac, 1), "in_progress");
    assert_eq!(machines.has_sent("not_started"), 0);
    let worktree = machines.worktree(1);
    git_run(&worktree, &["merge", "-q", "--no-edit", "hub/main"]);
    machines.agent_is("idle");
    machines.reported(&machines.on_mini());
}

/// The payloads of all messages `rework`, oldest first, each with its id.
fn reworks(machines: &Machines) -> Vec<(String, Value)> {
    let messages = machines.hub.messages().into_iter();
    let reworks = messages.filter(|message| message.kind == "rework");
    let payload = |payload: &str| serde_json::from_str(payload).expect("json");
    reworks
        .map(|message| (message.id, payload(&message.payload)))
        .collect()
}

/// How often `mini` has said that it lacks commits for the Rework.
fn lacks(machines: &Machines) -> usize {
    let messages = machines.hub.messages().into_iter();
    let has = messages.filter(|message| message.kind == "has");
    let about = has.filter(|message| !message.payload.contains(r#""dispatch":null"#));
    about.filter(|it| it.payload.contains("dispatch")).count()
}

#[test]
fn a_rework_begins_at_once_if_the_base_branch_was_there_first() {
    for agent in [IsThere, IsNew] {
        let machines = in_review(agent);
        machines.hub.hold_back("rework");
        let newest = machines.merge_fails("other");
        succeeded(machines.mac.tick());
        has_base_branch(&machines, &newest);
        assert_eq!(told(&machines, "it does not fit to other"), 0);

        machines.hub.deliver("rework");
        machines.mini_takes_it_up();
        can_merge(&machines, agent, &newest);
        let [(_, rework)] = &reworks(&machines)[..] else {
            panic!("{:?}", reworks(&machines));
        };
        assert_eq!(rework["by"], "merge");
        assert_eq!(
            rework["base"],
            json!({ "branch": "main", "commit": newest })
        );
        assert_eq!(rework.get("repeats"), None);
        assert_eq!(lacks(&machines), 0);
        goes_on(&machines, agent, &newest);
    }
}

#[test]
fn a_rework_waits_for_a_base_branch_that_comes_later() {
    for agent in [IsThere, IsNew] {
        let machines = in_review(agent);
        let before = machines.base();
        machines.hub.hold_back("base");
        let newest = machines.merge_fails("other");
        succeeded(machines.mac.tick());
        machines.mini_waits();
        for _ in 0..2 {
            succeeded(machines.mini.tick());
        }
        assert_eq!(told(&machines, "it does not fit to other"), 0);
        assert_eq!(base_there(&machines), before);
        assert_eq!(status_there(&machines), "review");
        assert_eq!(lacks(&machines), 1);

        // `mac` sends it once more, but the base branch gets there first.
        machines.hub.hold_back("rework");
        succeeded(machines.mac.tick());
        let [(first, _), (_, second)] = &reworks(&machines)[..] else {
            panic!("{:?}", reworks(&machines));
        };
        assert_eq!(second["repeats"], json!(first));
        machines.hub.deliver("base");
        has_base_branch(&machines, &newest);
        succeeded(machines.mini.tick());
        machines.mini_is_done_with_it();
        can_merge(&machines, agent, &newest);

        machines.hub.deliver("rework");
        succeeded(machines.mini.tick());
        assert_eq!(lacks(&machines), 1);
        goes_on(&machines, agent, &newest);
    }
}

#[test]
fn a_rework_that_comes_once_more_brings_the_base_branch() {
    for agent in [IsThere, IsNew] {
        let machines = in_review(agent);
        machines.hub.hold_back("base");
        let newest = machines.merge_fails("other");
        succeeded(machines.mac.tick());
        machines.mini_waits();
        machines.mini_takes_it_up();
        can_merge(&machines, agent, &newest);
        let [(first, _), (_, second)] = &reworks(&machines)[..] else {
            panic!("{:?}", reworks(&machines));
        };
        assert_eq!(second["repeats"], json!(first));
        assert_eq!(second["base"]["commit"], json!(newest));

        // What was late changes nothing any more.
        machines.hub.deliver("base");
        goes_on(&machines, agent, &newest);
    }
}

/// The Hub does not take the file with the commits, or Git cannot make it. So the second message
/// goes without it, and that is the end of waiting.
#[test]
fn a_rework_whose_base_branch_never_comes_is_up_to_the_human() {
    for (is_packed, why) in [(true, "TOO_LARGE"), (false, "could not be packed")] {
        let machines = in_review(IsThere);
        let demo = machines.mac.path("demo");
        machines.hub.hold_back("base");
        machines.merge_fails("other");
        succeeded(machines.mac.tick());
        machines.mini_waits();
        if is_packed {
            let too_large = Fault::Error {
                code: "TOO_LARGE".to_string(),
                status: 413,
                data: Value::Null,
            };
            machines.hub.fail_after(0, "blobs.begin", Some(too_large));
        } else {
            git_run(&demo, &["branch", "-m", "main", "away"]);
        }
        succeeded(machines.mac.tick());
        succeeded(machines.mac.tick());
        let [(first, _), (_, second)] = &reworks(&machines)[..] else {
            panic!("{:?}", reworks(&machines));
        };
        assert_eq!(second["repeats"], json!(first));
        machines.mini_takes_it_up();
        machines.pass_on();
        assert_eq!(lacks(&machines), 2);
        machines.is_the_humans_turn(why);
        assert_eq!(status_there(&machines), "review");

        // Nobody begins now that the human knows of it, although the commits get there with others.
        match is_packed {
            true => machines.hub.fail_after(0, "blobs.begin", None),
            false => git_run(&demo, &["branch", "-m", "away", "main"]),
        }
        machines.hub.deliver("base");
        let newer = machines.commit_on_mac(&demo, "newer");
        succeeded(machines.mac.tick());
        has_base_branch(&machines, &newer);
        machines.pass_on();
        succeeded(machines.mini.tick());
        assert_eq!(told(&machines, "it does not fit to other"), 0);
        assert_eq!(status(&machines.mac, 1), "review");
        assert_eq!(reworks(&machines).len(), 2);

        // The human can return it as ever.
        machines.return_it("try again");
        machines.mini_takes_it_up();
        assert_eq!(told(&machines, "try again"), 1);
    }
}

/// It does not say which commit has to be there, so nobody waits for it.
#[test]
fn a_rework_from_an_earlier_version_begins_at_once() {
    let machines = in_review(IsThere);
    let before = machines.base();
    machines.hub.hold_back("base");
    let earlier = "CREATE TRIGGER earlier AFTER INSERT ON outgoing_message
                   WHEN NEW.kind = 'rework' BEGIN
                     UPDATE outgoing_message SET payload = json_remove(payload, '$.base')
                     WHERE id = NEW.id;
                   END";
    let mac = database(&machines.mac);
    mac.execute_batch(earlier).expect("a trigger");
    machines.merge_fails("other");
    machines.mini_takes_it_up();
    assert_eq!(reworks(&machines)[0].1.get("base"), None);
    assert_eq!(told(&machines, "it does not fit to other"), 1);
    assert_eq!(base_there(&machines), before);
    assert_eq!(lacks(&machines), 0);
}

/// `mini` has said that it lacks commits, and `mac` hears of it only after the human has returned
/// the item once more. The merge has still to be made up for.
#[test]
fn a_rework_that_waits_makes_room_for_what_the_human_wants() {
    for agent in [IsThere, IsNew] {
        let machines = in_review(agent);
        machines.hub.hold_back("base");
        let newest = machines.merge_fails("other");
        succeeded(machines.mac.tick());
        machines.mini_waits();
        machines.mac.ok(&["item", "move", "S-1", "review"]);
        machines.return_it("no tests");
        succeeded(machines.mac.tick());
        let [_, (second, rework), rest @ ..] = &reworks(&machines)[..] else {
            panic!("{:?}", reworks(&machines));
        };
        assert_eq!(rework["by"], "human");
        assert_eq!(rework["base"]["commit"], json!(newest));
        assert!(rest.iter().all(|(_, it)| it["repeats"] == json!(second)));

        // Both can get there together, and the second one has to wait then until the first one is
        // found to lack something.
        wait_until("an agent has the reason", || {
            machines.pass_on();
            told(&machines, "no tests") > 0
        });
        machines.hub.deliver("base");
        for _ in 0..3 {
            machines.pass_on();
        }
        machines.mini_is_done_with_it();
        assert_eq!(told(&machines, "no tests"), 1);
        assert_eq!(told(&machines, "it does not fit to other"), 0);
        assert_eq!(base_there(&machines), newest);
        assert_eq!(status(&machines.mac, 1), "in_progress");
        assert_eq!(reworks(&machines).len(), 3);
        assert_eq!(lacks(&machines), 1);
        assert_eq!(events(&machines.mac, 1, "dispatch_failed"), [""; 0]);
    }
}
