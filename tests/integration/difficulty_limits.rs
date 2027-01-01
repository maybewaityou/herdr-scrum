//! `max_difficulty` in `[machines.NAME]` of the main machine: a machine gets items of this
//! difficulty and easier ones, whether a human names it or the start queue chooses it. What is at
//! work there goes on, see also `a_machine_finishes_what_has_become_too_hard_for_it` in
//! [`crate::rework_elsewhere`].

use std::fs;

use serde_json::{Value, json};

use crate::dispatch_queue::with_limits;
use crate::dispatching::Machines;
use crate::machine_choice::{RANKED, outcomes, three_machines};

fn too_hard(item: &str, rating: &str, machine: &str, limit: &str) -> String {
    format!(
        "{item} is {rating}, and {machine} only takes items up to {limit}: \
         `[machines.{machine}] max_difficulty = \"{limit}\"` in config.toml"
    )
}

fn limit(machine: &str, difficulty: &str) -> String {
    format!("[machines.{machine}]\nmax_difficulty = \"{difficulty}\"\n")
}

impl Machines {
    fn set_difficulty(&self, key: &str, difficulty: &str) {
        self.mac
            .ok(&["item", "edit", key, "--difficulty", difficulty]);
    }

    /// The item has left the queue, and the human knows why.
    #[track_caller]
    fn has_left_the_queue(&self, key: &str, why: &str) {
        self.is_told(key, why);
        assert_eq!(self.history(key, "queued_start_failed"), [why]);
    }

    fn is_queued(&self, key: &str) -> bool {
        self.show(key)["queued_start"].is_object()
    }
}

/// S-1 is hard, S-2 easy, and nobody has said how hard S-3 is.
#[test]
fn a_machine_refuses_what_is_too_hard_for_it() {
    let machines = Machines::new();
    let mac = &machines.mac;
    machines.set_difficulty("S-1", "hard");
    machines.set_difficulty("S-2", "easy");
    let config = format!("{}{}", limit("mini", "medium"), limit("mac", "easy"));
    mac.configure(&format!("enabled = true\n{config}"));
    let plan = |name: &str, item: Value| {
        let path = mac.path(name);
        fs::write(&path, json!({ "items": [item] }).to_string()).expect("write");
        path.to_str().expect("UTF-8").to_string()
    };
    let new = plan(
        "new.json",
        json!({ "title": "planned", "machine": "mini", "difficulty": "hard" }),
    );
    let reused = plan(
        "reused.json",
        json!({ "title": "first", "existing_key": "S-1", "machine": "mini" }),
    );
    let before = mac.ok(&["item", "list", "--json"]);
    let hard = too_hard("S-1", "hard", "mini", "medium");
    let named = |title: &str| too_hard(&format!("\"{title}\""), "hard", "mini", "medium");
    let on_mac = too_hard("S-3", "medium by default", "mac", "easy");
    for (args, why) in [
        (
            &[
                "item",
                "new",
                "work",
                "--machine",
                "mini",
                "--difficulty",
                "hard",
            ][..],
            &named("work"),
        ),
        (&["item", "edit", "S-1", "--machine", "mini"], &hard),
        (&["item", "edit", "S-3", "--machine", "mac"], &on_mac),
        (
            &["plan", "--from", &new, "--mode", "append"],
            &named("planned"),
        ),
        (
            &["plan", "--from", &new, "--mode", "append", "--dry-run"],
            &named("planned"),
        ),
        (&["plan", "--from", &reused, "--mode", "append"], &hard),
        (&["item", "start", "S-1", "--on", "mini"], &hard),
        (&["item", "start", "S-1", "--on", "mini", "--force"], &hard),
        (
            &["item", "start", "S-1", "--on", "mini", "--dry-run"],
            &hard,
        ),
        (&["item", "start", "S-1", "--on", "mini", "--queue"], &hard),
        // This computer is a machine like the others. With the queue, `mini` would get it.
        (&["item", "start", "S-3"], &on_mac),
        (&["item", "start", "S-3", "--on", "mac"], &on_mac),
    ] {
        let said = machines.refused(args);
        assert!(said.contains(why), "{args:?}: {said}");
        let what_to_do = "change the difficulty of the item or this setting, or choose another";
        assert!(said.contains(what_to_do), "{args:?}: {said}");
    }
    assert_eq!(mac.ok(&["item", "list", "--json"]), before);
    assert!(machines.starts().is_empty());

    // Both ways out, and what a machine does take.
    mac.ok(&[
        "item",
        "edit",
        "S-1",
        "--machine",
        "mini",
        "--difficulty",
        "medium",
    ]);
    mac.ok(&["item", "start", "S-1", "S-3", "--on", "mini"]);
    assert_eq!(machines.starts().len(), 2);
    let here = machines.start_here(&["item", "start", "S-2", "--json"]);
    assert!(here.contains("\"agent_name\""), "{here}");
}

#[test]
fn the_queue_only_chooses_machines_that_take_the_item() {
    let limits = "[machines.air]\npriority = 1\nmax_difficulty = \"easy\"\n\
                  [machines.mini]\npriority = 2\nmax_difficulty = \"medium\"\n";
    let machines = three_machines(5, limits);
    machines.set_difficulty("S-1", "hard");
    machines.set_difficulty("S-2", "easy");
    machines.set_difficulty("S-4", "medium");
    machines.set_difficulty("S-5", "hard");
    // `air` is the first one, but not for these: they go to the next that takes them.
    let said = machines.queue(&["S-2", "S-3", "S-4", "S-1"], &[]);
    assert_eq!(outcomes(&said), ["air", "mini", "mini", "mac"]);
    assert_eq!(machines.given_away(), ["S-2 air", "S-3 mini", "S-4 mini"]);

    // With a limit for this computer as well, nobody takes the hard ones.
    let config = format!("{limits}{}", limit("mac", "medium"));
    machines.mac.configure(&format!("enabled = true\n{config}"));
    for more in [&[][..], &["--dry-run"], &["--anywhere"]] {
        let args = [&["item", "start", "S-5", "--queue"], more].concat();
        let said = machines.refused(&args);
        let why = "S-5 cannot be queued: it is hard, and no machine of the board takes such items";
        assert!(said.contains(why), "{args:?}: {said}");
        let what_to_do = "see `[machines.NAME] max_difficulty` in config.toml; change the \
                          difficulty of the item or such a setting\n";
        assert!(
            said.ends_with(what_to_do),
            "there is no such machine: {said}"
        );
    }
    assert!(!machines.is_queued("S-5"));
    // S-1 was at work here before that.
    assert_eq!(machines.status("S-1"), "in_progress");
}

/// The queue is to choose for all of them, and no machine has room yet.
#[test]
fn what_no_machine_takes_any_more_leaves_the_queue() {
    let no_room = format!("[wip_limits]\nin_progress = 0\n{RANKED}");
    let machines = three_machines(4, &no_room);
    let mac = &machines.mac;
    machines.set_difficulty("S-4", "easy");
    machines.queue(&["S-1", "S-2", "S-3", "S-4"], &[]);
    let set = |limits: [&str; 3]| {
        let [air, mini, mac_limit] = limits;
        let config = format!(
            "enabled = true\n[wip_limits]\nin_progress = 0\n\
             [machines.air]\npriority = 1\nmax_difficulty = \"{air}\"\n\
             [machines.mini]\nmax_difficulty = \"{mini}\"\n\
             [machines.mac]\nmax_difficulty = \"{mac_limit}\"\n"
        );
        mac.configure(&config);
    };
    set(["easy", "medium", "medium"]);
    machines.tick();
    mac.ok(&["sync"]);
    assert_eq!(mac.notifications(), "", "`mini` still takes them all");

    // The difficulty changes, and then the setting.
    machines.set_difficulty("S-1", "hard");
    let see = "see `[machines.NAME] max_difficulty` in config.toml";
    let hard = format!("no machine of the board takes hard items, {see}");
    machines.tick();
    machines.has_left_the_queue("S-1", &hard);
    assert!(machines.is_queued("S-2") && machines.is_queued("S-3"));

    machines.set_difficulty("S-2", "medium");
    set(["easy", "easy", "easy"]);
    mac.ok(&["sync"]);
    let medium = format!("no machine of the board takes medium items, {see}");
    machines.has_left_the_queue("S-2", &medium);
    let by_default =
        format!("no machine of the board takes medium items, which this one is by default, {see}");
    machines.has_left_the_queue("S-3", &by_default);
    assert!(machines.is_queued("S-4"), "it is easy");
    assert_eq!(machines.waiting_for_the_human(), 3);
}

/// S-1 is at work at `mini`, and S-2 and S-3 wait for room there.
#[test]
fn what_its_machine_does_not_take_any_more_leaves_the_queue() {
    let limits = "in_progress = 1";
    let machines = with_limits(limits);
    let mac = &machines.mac;
    mac.ok(&["item", "start", "S-1", "S-2", "S-3", "--queue"]);
    machines.started(&machines.start());
    machines.set_difficulty("S-1", "hard");
    machines.set_difficulty("S-2", "hard");
    let config = |limit: &str| {
        let machine = format!("[machines.mini]\nmax_difficulty = \"{limit}\"\n");
        mac.configure(&format!(
            "enabled = true\n[wip_limits]\n{limits}\n{machine}"
        ));
    };
    config("hard");
    machines.tick();
    assert!(machines.is_queued("S-2"));

    config("medium");
    machines.tick();
    let setting = |limit| format!("`[machines.mini] max_difficulty = \"{limit}\"` in config.toml");
    let why = format!("mini takes no hard items: {}", setting("medium"));
    machines.has_left_the_queue("S-2", &why);
    assert_eq!(machines.show("S-2")["item"]["machine"], "mini");
    assert!(machines.is_queued("S-3"));
    config("easy");
    machines.tick();
    let why = format!(
        "mini takes no medium items, which this one is by default: {}",
        setting("easy")
    );
    machines.has_left_the_queue("S-3", &why);
    // S-1 was there before that.
    assert_eq!(machines.status("S-1"), "in_progress");
    assert_eq!(machines.starts().len(), 1);
}

/// Only this computer has a limit, and nothing says which machine comes first. S-1 is hard, S-2
/// easy, and nobody has said how hard the others are.
#[test]
fn what_is_too_hard_for_this_computer_goes_to_another_one() {
    let machines = three_machines(5, &limit("mac", "medium"));
    let mac = &machines.mac;
    machines.set_difficulty("S-1", "hard");
    machines.set_difficulty("S-2", "easy");
    let all = ["S-1", "S-2", "S-3"];
    let shown = mac.ok(&[&["item", "start"], &all[..], &["--queue", "--dry-run"]].concat());
    let chosen = "chosen by the queue";
    assert!(
        shown.contains(&format!("machine: air, {chosen}\n")),
        "{shown}"
    );
    assert_eq!(shown.matches(chosen).count(), 1, "{shown}");
    assert!(machines.starts().is_empty());

    let said = machines.queue(&all, &[]);
    assert_eq!(outcomes(&said), ["air", "no choice", "no choice"]);
    assert_eq!(machines.given_away(), ["S-1 air"]);
    let choice = machines.history("S-1", "machine_changed");
    assert_eq!(choice, ["the start queue chose air"]);
    for key in ["S-2", "S-3"] {
        assert_eq!(machines.status(key), "in_progress");
        let begun = machines.history(key, "machine_changed");
        assert_eq!(begun, ["started on mac"]);
    }

    // Without the queue, the human says where.
    machines.set_difficulty("S-4", "hard");
    let said = machines.refused(&["item", "start", "S-4"]);
    assert!(
        said.contains(&too_hard("S-4", "hard", "mac", "medium")),
        "{said}"
    );
    // Without a shared board, there is nobody else.
    mac.ok(&["item", "take-back", "S-1"]);
    mac.ok(&["boards", "unshare"]);
    let said = machines.refused(&["item", "start", "S-4", "--queue"]);
    assert!(
        said.contains(&too_hard("S-4", "hard", "mac", "medium")),
        "{said}"
    );
}

/// There is no room on this computer, so its items wait.
#[test]
fn an_item_in_the_queue_goes_by_its_difficulty_and_the_limit_of_this_computer_now() {
    let machines = three_machines(4, "[wip_limits.machines]\nmac = 0\n");
    let mac = &machines.mac;
    let configure = |limit: &str| {
        let config = format!("enabled = true\n[wip_limits.machines]\nmac = 0\n{limit}");
        mac.configure(&config);
    };
    let start = |key: &str| machines.show(key)["queued_start"].clone();
    machines.queue(&["S-1", "S-2", "S-3"], &[]);
    configure(&limit("mac", "medium"));
    mac.ok(&["sync"]);
    machines.tick();
    assert!(machines.starts().is_empty(), "it takes them all");

    // The difficulty changes.
    machines.set_difficulty("S-1", "hard");
    let expected = json!({ "now": "air", "waits_for": null });
    assert_eq!(start("S-1")["machine_choice"], expected);
    assert_eq!(start("S-2").get("machine_choice"), None);
    machines.set_difficulty("S-1", "medium");
    assert_eq!(start("S-1").get("machine_choice"), None);
    machines.tick();
    assert!(
        machines.starts().is_empty(),
        "it is for this computer again"
    );
    machines.set_difficulty("S-1", "hard");
    machines.tick();
    assert_eq!(machines.given_away(), ["S-1 air"]);

    // The setting changes.
    machines.set_difficulty("S-3", "easy");
    configure(&limit("mac", "easy"));
    machines.tick();
    assert_eq!(machines.given_away(), ["S-1 air", "S-2 mini"]);
    assert!(machines.is_queued("S-3"));

    // Nobody takes it.
    machines.set_difficulty("S-3", "hard");
    let nobody = ["air", "mini", "mac"].map(|name| limit(name, "medium"));
    configure(&nobody.concat());
    mac.ok(&["sync"]);
    let why = "no machine of the board takes hard items, see `[machines.NAME] max_difficulty` in \
               config.toml";
    machines.has_left_the_queue("S-3", why);
    assert_eq!(machines.waiting_for_the_human(), 1);
}

/// S-1 is assigned to `mini`, which takes items up to medium.
#[test]
fn whoever_changes_a_difficulty_hears_that_the_item_is_too_hard_for_its_machine() {
    let machines = Machines::new();
    let mac = &machines.mac;
    mac.ok(&["item", "edit", "S-1", "--machine", "mini"]);
    mac.configure(&format!("enabled = true\n{}", limit("mini", "medium")));
    let warning = |args: &[&str]| -> String {
        let output = mac.run(args);
        assert!(output.status.success(), "{output:?}");
        String::from_utf8(output.stderr).expect("UTF-8")
    };
    let edit = |difficulty: &str| {
        let edit = ["item", "edit", "S-1", "--difficulty", difficulty, "--json"];
        let said = warning(&edit);
        assert_eq!(machines.show("S-1")["item"]["difficulty"], difficulty);
        said
    };
    let expected = "warning: S-1 is hard now, and mini only takes items up to medium: \
                    `[machines.mini] max_difficulty = \"medium\"` in config.toml; it cannot be \
                    started there unless you change its difficulty or this setting, or assign it to \
                    another machine\n";
    assert_eq!(edit("hard"), expected);
    assert_eq!(edit("easy"), "");
    // An agent has judged it anew.
    let refinement = mac.path("refinement.json");
    fs::write(&refinement, r#"{"difficulty":"hard"}"#).expect("write");
    let refinement = refinement.to_str().expect("UTF-8");
    let refined = warning(&["item", "refine", "S-1", "--from", refinement, "--apply"]);
    assert!(refined.contains(expected), "{refined}");
    let said = machines.refused(&["item", "start", "S-1"]);
    assert!(
        said.contains(&too_hard("S-1", "hard", "mini", "medium")),
        "{said}"
    );

    // What goes on is no reason to say anything: first on its way, and then at work there.
    edit("medium");
    mac.ok(&["item", "start", "S-1"]);
    assert_eq!(edit("hard"), "");
    edit("easy");
    machines.started(&machines.start());
    assert_eq!(machines.status("S-1"), "in_progress");
    assert_eq!(edit("hard"), "");
}

/// A plan that changes the difficulty of a reused item so that it is too hard for its machine
/// warns in the preview and when it is applied, in the text output and in `--json`, and saves it.
#[test]
fn a_plan_that_makes_a_reused_item_too_hard_warns_and_still_saves() {
    let machines = Machines::new();
    let mac = &machines.mac;
    for key in ["S-1", "S-2"] {
        mac.ok(&["item", "edit", key, "--machine", "mini"]);
    }
    mac.configure(&format!("enabled = true\n{}", limit("mini", "medium")));
    let write = |name: &str, item: Value| {
        let path = mac.path(name);
        fs::write(&path, json!({ "items": [item] }).to_string()).expect("write");
        path.to_str().expect("UTF-8").to_string()
    };
    let first = write(
        "first.json",
        json!({ "title": "first", "existing_key": "S-1", "difficulty": "hard" }),
    );
    let expected = "warning: S-1 is hard now, and mini only takes items up to medium: \
                    `[machines.mini] max_difficulty = \"medium\"` in config.toml; it cannot be \
                    started there unless you change its difficulty or this setting, or assign it \
                    to another machine";

    let before = mac.ok(&["item", "list", "--json"]);
    let output = mac.run(&["plan", "--from", &first, "--mode", "append", "--dry-run"]);
    assert!(output.status.success(), "{output:?}");
    let stdout = String::from_utf8(output.stdout).expect("UTF-8");
    let stderr = String::from_utf8(output.stderr).expect("UTF-8");
    assert!(stdout.contains(expected), "{stdout}");
    assert!(stderr.is_empty(), "{stderr}");
    assert_eq!(mac.ok(&["item", "list", "--json"]), before);

    let output = mac.run(&[
        "plan",
        "--from",
        &first,
        "--mode",
        "append",
        "--dry-run",
        "--json",
    ]);
    assert!(output.status.success(), "{output:?}");
    let preview: Value = serde_json::from_slice(&output.stdout).expect("json");
    let warning = expected.strip_prefix("warning: ").expect("prefix");
    assert_eq!(preview["dry_run"], true);
    assert_eq!(preview["warnings"], json!([warning]));
    assert_eq!(mac.ok(&["item", "list", "--json"]), before);

    let output = mac.run(&["plan", "--from", &first, "--mode", "append"]);
    assert!(output.status.success(), "{output:?}");
    let stderr = String::from_utf8(output.stderr).expect("UTF-8");
    assert!(stderr.contains(expected), "{stderr}");
    assert_eq!(machines.show("S-1")["item"]["difficulty"], "hard");

    let second = write(
        "second.json",
        json!({ "title": "second", "existing_key": "S-2", "difficulty": "hard" }),
    );
    let output = mac.run(&["plan", "--from", &second, "--mode", "append", "--json"]);
    assert!(output.status.success(), "{output:?}");
    let applied: Value = serde_json::from_slice(&output.stdout).expect("json");
    let warning = warning.replace("S-1", "S-2");
    assert_eq!(applied["warnings"], json!([warning]));
    assert_eq!(machines.show("S-2")["item"]["difficulty"], "hard");
}

/// A plan that leaves the difficulty alone, or stays within the limit, is quiet.
#[test]
fn a_plan_warns_only_when_it_makes_a_reused_item_too_hard() {
    let machines = Machines::new();
    let mac = &machines.mac;
    mac.ok(&[
        "item",
        "edit",
        "S-1",
        "--machine",
        "mini",
        "--difficulty",
        "easy",
    ]);
    mac.configure(&format!("enabled = true\n{}", limit("mini", "medium")));
    let write = |name: &str, item: Value| {
        let path = mac.path(name);
        fs::write(&path, json!({ "items": [item] }).to_string()).expect("write");
        path.to_str().expect("UTF-8").to_string()
    };
    let quiet = |name: &str, item: Value| {
        let plan = write(name, item);
        let output = mac.run(&["plan", "--from", &plan, "--mode", "append", "--dry-run"]);
        assert!(output.status.success(), "{output:?}");
        let said = [output.stdout, output.stderr].concat();
        let said = String::from_utf8(said).expect("UTF-8");
        assert!(!said.contains("warning:"), "{said}");
        let output = mac.run(&[
            "plan",
            "--from",
            &plan,
            "--mode",
            "append",
            "--dry-run",
            "--json",
        ]);
        assert!(output.status.success(), "{output:?}");
        let preview: Value = serde_json::from_slice(&output.stdout).expect("json");
        assert_eq!(preview["warnings"], json!([]));
        plan
    };
    // Changed, but within the limit.
    let medium = quiet(
        "medium.json",
        json!({ "title": "first", "existing_key": "S-1", "difficulty": "medium" }),
    );
    // Unchanged: no difficulty, or the one that it has.
    quiet(
        "unchanged.json",
        json!({ "title": "first", "existing_key": "S-1" }),
    );
    quiet(
        "same.json",
        json!({ "title": "first", "existing_key": "S-1", "difficulty": "easy" }),
    );

    let output = mac.run(&["plan", "--from", &medium, "--mode", "append", "--json"]);
    assert!(output.status.success(), "{output:?}");
    let applied: Value = serde_json::from_slice(&output.stdout).expect("json");
    assert_eq!(applied["warnings"], json!([]));
    assert_eq!(machines.show("S-1")["item"]["difficulty"], "medium");

    // The same difficulty again, now in the active sprint.
    let output = mac.run(&["plan", "--from", &medium, "--mode", "append", "--json"]);
    assert!(output.status.success(), "{output:?}");
    let applied: Value = serde_json::from_slice(&output.stdout).expect("json");
    assert_eq!(applied["warnings"], json!([]));
    assert_eq!(machines.show("S-1")["item"]["difficulty"], "medium");
}

/// S-2 is assigned to this computer, so it goes nowhere else.
#[test]
fn this_computer_keeps_to_its_limit_and_finishes_what_it_has() {
    let machines = Machines::new();
    let mac = &machines.mac;
    let configure = |limit: &str| {
        let config = format!("enabled = true\n[wip_limits]\nin_progress = 1\n{limit}");
        mac.configure(&config);
    };
    configure("");
    mac.ok(&["item", "edit", "S-2", "--machine", "mac"]);
    machines.start_here(&["item", "start", "S-1", "S-2", "S-3", "--queue"]);
    assert_eq!(machines.status("S-1"), "in_progress");
    machines.set_difficulty("S-3", "easy");
    machines.set_difficulty("S-1", "hard");
    configure(&limit("mac", "easy"));
    mac.ok(&["sync"]);
    let why = "mac takes no medium items, which this one is by default: \
               `[machines.mac] max_difficulty = \"easy\"` in config.toml";
    machines.has_left_the_queue("S-2", why);
    assert!(machines.is_queued("S-3"));

    // Its agent is gone by now, and a new one goes on with the rework.
    assert_eq!(machines.status("S-1"), "in_progress");
    mac.ok(&["item", "move", "S-1", "review", "--summary", "done"]);
    mac.ok(&["item", "unlink", "S-1"]);
    let said = machines.start_here(&["item", "rework", "S-1", "no tests"]);
    assert!(said.contains("S-1"), "{said}");
    assert_eq!(machines.status("S-1"), "in_progress");
    assert!(machines.show("S-1")["item"]["agent_name"].is_string());
}

#[test]
fn a_copy_is_only_assigned_to_a_machine_that_takes_it() {
    let machines = Machines::new();
    let mac = &machines.mac;
    mac.ok(&["item", "edit", "S-1", "--machine", "mini"]);
    let backup = mac.path("backup.json");
    let backup = backup.to_str().expect("UTF-8");
    mac.ok(&["backup", "--out", backup]);
    mac.ok(&["restore", "--from", backup, "--as-slug", "other"]);
    let transfer = |more: &[&str]| -> (Value, String) {
        let args = ["item", "transfer", "S-1", "--to-board", "other", "--json"];
        let output = mac.run(&[&args[..], more].concat());
        assert!(output.status.success(), "{output:?}");
        let said: Value = serde_json::from_slice(&output.stdout).expect("json");
        let warning = String::from_utf8(output.stderr).expect("UTF-8");
        (said["item"]["machine"].clone(), warning)
    };
    let start = "warning: the copy is not assigned to a machine: ";
    for (setting, why) in [
        (
            "assign = false",
            "mini gets no new items: `[machines.mini] assign = false` in config.toml".to_string(),
        ),
        (
            "max_difficulty = \"easy\"",
            too_hard("S-1", "medium by default", "mini", "easy"),
        ),
    ] {
        mac.configure(&format!("enabled = true\n[machines.mini]\n{setting}\n"));
        let (machine, warning) = transfer(&["--copy"]);
        assert_eq!(machine, Value::Null);
        assert!(warning.contains(&format!("{start}{why}")), "{warning}");
    }
    assert_eq!(machines.show("S-1")["item"]["machine"], "mini");
    mac.configure("enabled = true\n[machines.mini]\nmax_difficulty = \"medium\"\n");
    let (machine, warning) = transfer(&["--copy"]);
    assert_eq!((machine, warning.contains(start)), (json!("mini"), false));
}
