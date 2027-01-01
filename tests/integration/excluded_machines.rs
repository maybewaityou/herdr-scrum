//! `[machines]` in the settings of the main machine: which priority a machine has, and which ones
//! get no new items. What is at work there goes on, see also
//! `an_excluded_machine_finishes_what_it_has` in [`crate::rework_elsewhere`] and
//! `a_computer_that_starts_nothing_itself_works_for_others` in [`crate::received`].

use std::fs;

use serde_json::{Value, json};

use crate::dispatch_queue::with_limits;
use crate::dispatching::Machines;

const WHY: &str = "mini gets no new items: `[machines.mini] assign = false` in config.toml";
const NOT_ON_MINI: &str = "S-1 cannot be started on mini, which gets no new items: \
                           `[machines.mini] assign = false` in config.toml";

/// Go on with these settings on `mac`.
fn exclude(machines: &Machines, name: &str, limits: &str) {
    let excluded = format!("[machines.{name}]\nassign = false\n");
    let config = format!("enabled = true\n[wip_limits]\n{limits}\n{excluded}");
    machines.mac.configure(&config);
}

fn line_of<'a>(shown: &'a str, start: &str) -> &'a str {
    let mut lines = shown.lines();
    let line = lines.find(|line| line.starts_with(start));
    line.unwrap_or_else(|| panic!("{start}: {shown}"))
}

#[test]
fn the_settings_of_the_machines_are_shown_where_they_are_listed() {
    let machines = Machines::new();
    let mac = &machines.mac;
    mac.ok(&["hub", "invite", "air"]);
    let settings = |shown: &str| {
        ["air", "mac", "mini"].map(|name| {
            let line = line_of(shown, &format!("    {name} ")).to_string();
            line.split("  ").last().expect("a column").to_string()
        })
    };
    let listed = |mac: &crate::watch::Home| -> Vec<Value> {
        let status = mac.ok(&["hub", "status", "--json"]);
        let status: Value = serde_json::from_str(&status).expect("json");
        let machines = status["machines"].as_array().expect("machines").iter();
        let settings = |it: &Value| {
            json!([
                it["name"],
                it["priority"],
                it["assign"],
                it["max_difficulty"]
            ])
        };
        machines.map(settings).collect()
    };
    let without = mac.ok(&["hub", "status"]);
    assert_eq!(
        settings(&without),
        ["not connected yet", "this computer", "online"]
    );
    assert_eq!(
        listed(mac),
        [
            json!(["air", 3, true, null]),
            json!(["mac", 3, true, null]),
            json!(["mini", 3, true, null])
        ]
    );
    assert!(!mac.ok(&["doctor"]).contains("[machines."));

    mac.configure(
        "enabled = true\n[machines.air]\npriority = 5\nassign = false\n\
         [machines.mac]\npriority = 1\nmax_difficulty = \"medium\"\n\
         [machines.mini]\npriority = 3\nmax_difficulty = \"easy\"\n\
         [machines.minni]\nassign = false\n",
    );
    let shown = mac.ok(&["hub", "status"]);
    assert_eq!(
        settings(&shown),
        [
            "priority 5, no new items",
            "priority 1, up to medium",
            "up to easy"
        ]
    );
    assert_eq!(
        listed(mac),
        [
            json!(["air", 5, false, null]),
            json!(["mac", 1, true, "medium"]),
            json!(["mini", 3, true, "easy"])
        ]
    );
    let doctor = mac.ok(&["doctor"]);
    let about: Vec<_> = doctor
        .lines()
        .filter(|it| it.starts_with("[machines."))
        .collect();
    assert_eq!(
        about,
        [
            "[machines.air]: OK (priority 5, no new items)",
            "[machines.mac]: OK (priority 1, up to medium)",
            "[machines.mini]: OK (up to easy)",
            "[machines.minni]: WARNING the hub knows no machine with this name",
        ]
    );

    mac.configure("enabled = true\n[machines.mini]\npriority = 6\n");
    let doctor = mac.ok(&["doctor"]);
    assert!(doctor.contains("config: ERROR"), "{doctor}");
    assert!(
        doctor.contains("[machines.mini] priority must be 1 to 5, not 6"),
        "{doctor}"
    );
    mac.configure("enabled = true\n[machines.mini]\nmax_difficulty = \"tricky\"\n");
    let doctor = mac.ok(&["doctor"]);
    let wrong = "max_difficulty must be one of easy, medium, hard, not \"tricky\"";
    assert!(
        doctor.contains("config: ERROR") && doctor.contains(wrong),
        "{doctor}"
    );
}

#[test]
fn an_alias_is_shown_in_hub_status_and_kept_out_of_commands() {
    let machines = Machines::new();
    let mac = &machines.mac;
    mac.configure("enabled = true\n[machines.mini]\nalias = \"M6 主机\"\n");
    let shown = mac.ok(&["hub", "status"]);
    assert!(
        shown.contains("mini (M6 主机)  "),
        "the alias comes after the real name: {shown}"
    );
    // The real name is still the column that the machines line up on.
    let platform = shown
        .lines()
        .find_map(|line| line.strip_prefix("    mac   "))
        .expect("this computer")
        .split_whitespace()
        .next()
        .expect("a platform");
    let mac_line = shown
        .lines()
        .find(|line| line.starts_with("    mac "))
        .expect("mac");
    let column = mac_line.find(platform).expect("the platform column");
    for (name, at) in [
        ("mac", mac_line.find(platform).expect("mac platform")),
        (
            "mini (M6 主机)",
            shown
                .lines()
                .find(|line| line.starts_with("    mini (M6 主机)  -"))
                .and_then(|line| line.find("  -"))
                .map(|at| at + 2)
                .expect("the mini platform column"),
        ),
    ] {
        let line = shown
            .lines()
            .find(|line| line.starts_with(&format!("    {name}")))
            .unwrap_or_else(|| panic!("{name}: {shown}"));
        let width: usize = line[..at]
            .chars()
            .map(|c| if c.is_ascii() { 1 } else { 2 })
            .sum();
        assert_eq!(width, column, "{name}: {line}");
    }

    let status: Value = serde_json::from_str(&mac.ok(&["hub", "status", "--json"])).expect("json");
    let machines = status["machines"].as_array().expect("machines");
    let mini = machines
        .iter()
        .find(|machine| machine["name"] == "mini")
        .expect("mini");
    assert_eq!(mini["alias"], "M6 主机");
    let mac_entry = machines
        .iter()
        .find(|machine| machine["name"] == "mac")
        .expect("mac");
    assert_eq!(mac_entry["alias"], Value::Null);
    assert_eq!(status["machine"], "mac");

    // Commands keep the real name, and do not accept the alias.
    mac.ok(&["item", "edit", "S-1", "--machine", "mini"]);
    let item: Value =
        serde_json::from_str(&mac.ok(&["item", "show", "S-1", "--json"])).expect("json");
    assert_eq!(item["item"]["machine"], "mini");
    let shown = mac.ok(&["item", "show", "S-1"]);
    assert!(shown.contains("mini"), "{shown}");
    assert!(!shown.contains("M6 主机"), "{shown}");
    let refused = mac.run(&["item", "edit", "S-2", "--machine", "M6 主机"]);
    assert!(!refused.status.success(), "{refused:?}");
}

#[test]
fn an_excluded_machine_gets_no_new_items() {
    let machines = Machines::new();
    let mac = &machines.mac;
    // S-1 is assigned to it already, and S-2 and S-3 are not.
    mac.ok(&["item", "edit", "S-1", "--machine", "mini"]);
    exclude(&machines, "mini", "");
    let plan = mac.path("plan.json");
    let items = r#"{"items":[{"title":"planned","machine":"mini"}]}"#;
    fs::write(&plan, items).expect("write");
    let plan = plan.to_str().expect("UTF-8");
    let before = mac.ok(&["item", "list", "--json"]);
    for (args, why) in [
        (&["item", "new", "work", "--machine", "mini"][..], WHY),
        (&["item", "edit", "S-2", "--machine", "mini"], WHY),
        (&["plan", "--from", plan, "--mode", "append"], WHY),
        (
            &["plan", "--from", plan, "--mode", "append", "--dry-run"],
            WHY,
        ),
        (&["item", "start", "S-1"], NOT_ON_MINI),
        (&["item", "start", "S-1", "--dry-run"], NOT_ON_MINI),
        (&["item", "start", "S-1", "--force"], NOT_ON_MINI),
        (&["item", "start", "S-1", "--queue"], NOT_ON_MINI),
        (
            &["item", "start", "S-2", "--on", "mini"],
            "S-2 cannot be started on mini",
        ),
        (
            &["item", "start", "S-2", "--on", "mini", "--queue"],
            "`[machines.mini] assign = false`",
        ),
    ] {
        let said = machines.refused(args);
        assert!(said.contains(why), "{args:?}: {said}");
    }
    assert_eq!(mac.ok(&["item", "list", "--json"]), before);
    assert!(machines.starts().is_empty());

    // Everything else about an item that it has can change, and it can go elsewhere.
    mac.ok(&[
        "item",
        "edit",
        "S-1",
        "--priority",
        "1",
        "--machine",
        "mini",
    ]);
    mac.ok(&["item", "edit", "S-1", "--machine", "mac"]);
    // A machine with the lowest priority still gets what a human gives to it.
    mac.configure("enabled = true\n[machines.mini]\npriority = 5\n");
    mac.ok(&["item", "start", "S-2", "--on", "mini"]);
    assert_eq!(machines.starts().len(), 1);
}

/// S-1 is at work there, S-2 waits for room and S-3 for S-2.
#[test]
fn what_waits_for_an_excluded_machine_is_up_to_the_human_and_the_rest_goes_on() {
    let limits = "in_progress = 1";
    let machines = with_limits(limits);
    let mac = &machines.mac;
    mac.ok(&["item", "depend", "S-3", "--on", "S-2"]);
    mac.ok(&["item", "start", "S-1", "S-2", "S-3", "--queue"]);
    assert!(machines.waits("S-2").is_some() && machines.waits("S-3").is_some());
    exclude(&machines, "mini", limits);
    machines.tick();
    for key in ["S-2", "S-3"] {
        machines.is_told(key, WHY);
        assert_eq!(machines.history(key, "queued_start_failed"), [WHY]);
        assert_eq!(machines.show(key)["item"]["machine"], "mini");
    }
    assert_eq!(machines.waiting_for_the_human(), 2);

    // What was dispatched before that starts there, and can be taken back.
    let [first] = &machines.starts()[..] else {
        panic!("{:?}", machines.starts());
    };
    machines.started(first);
    assert_eq!(machines.status("S-1"), "in_progress");
    mac.ok(&["item", "take-back", "S-1"]);
    assert_eq!(machines.status("S-1"), "ready");
    let said = machines.refused(&["item", "start", "S-1", "--on", "mini"]);
    assert!(said.contains(NOT_ON_MINI), "{said}");
    assert_eq!(machines.starts().len(), 1);
}

/// `mac` itself works on nothing new, and has the others do it.
#[test]
fn the_main_machine_can_exclude_itself() {
    let machines = Machines::new();
    let mac = &machines.mac;
    mac.ok(&["item", "depend", "S-2", "--on", "S-1"]);
    mac.ok(&["item", "edit", "S-3", "--machine", "mini"]);
    mac.ok(&["item", "start", "S-2", "--queue"]);
    assert!(machines.show("S-2")["queued_start"].is_object());
    exclude(&machines, "mac", "");
    mac.ok(&["sync"]);
    let why = "mac gets no new items: `[machines.mac] assign = false` in config.toml";
    machines.is_told("S-2", why);
    assert_eq!(machines.history("S-2", "queued_start_failed"), [why]);

    let on_mac = "S-1 cannot be started on mac, which gets no new items: \
                  `[machines.mac] assign = false` in config.toml";
    for more in [
        &[][..],
        &["--on", "mac", "--queue"],
        &["--on", "mac"],
        &["--dry-run"],
    ] {
        let args = [&["item", "start", "S-1"], more].concat();
        let said = machines.refused(&args);
        assert!(said.contains(on_mac), "{args:?}: {said}");
    }
    assert!(
        machines
            .refused(&["item", "edit", "S-1", "--machine", "mac"])
            .contains(why)
    );
    assert_eq!(machines.show("S-1")["item"]["machine"], Value::Null);
    // The queue chooses among the others.
    mac.ok(&["item", "start", "S-1", "S-3", "--queue"]);
    assert_eq!(machines.starts().len(), 2);
    assert_eq!(machines.show("S-1")["item"]["machine"], "mini");
}
