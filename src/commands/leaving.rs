//! `hub away` and `hub back` for the computer that they are run on.

use std::collections::BTreeSet;

use anyhow::bail;

use super::context::as_of;
use super::hub::{TIMER_WARNING, confirm_away};
use crate::cli::HubAwayArgs;
use crate::config::Config;
use crate::domain::facilitator::format_lasted;
use crate::service::leaving::{Leaving, Left, NotReady, Saved, Why, come_back, leave};
use crate::store::{Store, Told};

/// Say what becomes of the items here, ask if any goes on elsewhere, and wait until this computer can
/// be disconnected. It is an error if it had better not be.
pub(super) fn away(store: &mut Store, args: &HubAwayArgs) -> anyhow::Result<()> {
    let plan = Leaving::of(store)?;
    show(&plan, args.keep);
    if !args.keep && !args.yes && !plan.unfinished.is_empty() {
        confirm_away(&plan.machine)?;
    }
    // Not to stdout, which is for the result.
    let left = leave(store, &Config::load(), args.keep, |line| {
        eprintln!("{line}")
    })?;
    if args.json {
        println!("{}", serde_json::to_string_pretty(&json(&plan, &left))?);
    } else {
        print(&plan, &left);
    }
    for problem in &left.problems {
        eprintln!("warning: {problem}");
    }
    if !left.untold.is_empty() {
        let (names, why) = (left.untold.join(", "), left.hub_problem.as_deref());
        eprintln!("warning: {}", not_told(&names, "leaves", why));
    }
    if !left.is_seen_to && !(left.can_disconnect() && left.untold.is_empty()) {
        eprintln!("warning: {TIMER_WARNING}");
    }
    if !left.not_ready.is_empty() {
        let again = "run `herdr-scrum hub away` again to go on waiting";
        bail!("{} is still needed here; {again}", plan.machine);
    }
    Ok(())
}

/// What happens next, before anything has.
fn show(plan: &Leaving, keep: bool) {
    let Leaving { machine, .. } = plan;
    let main_machines = plan.main_machines.join(", ");
    if plan.unfinished.is_empty() {
        eprintln!("No item is being worked on here.");
    } else {
        if keep {
            eprintln!("These stay on {machine} and are finished here:");
        } else {
            eprintln!(
                "These go on at another machine, which {main_machines} chooses. Their agents here \
                 are stopped, and all that they have done is sent there first:"
            );
        }
        for (name, has_started) in &plan.unfinished {
            let note = if *has_started {
                ""
            } else {
                " · no agent has started yet"
            };
            eprintln!("  {name}{note}");
        }
    }
    if !plan.reported.is_empty() {
        eprintln!("In Review, and stay there: {}.", plan.reported.join(", "));
    }
    if !plan.own_boards.is_empty() {
        eprintln!(
            "{machine} is the main machine of {}: nothing happens there while it is gone.",
            plan.own_boards.join(", ")
        );
    }
    eprintln!("{machine} gets no new items until it is back.");
}

fn print(plan: &Leaving, left: &Left) {
    let machine = &plan.machine;
    if !left.handed_over.is_empty() {
        println!(
            "handed over, with all that was done here: {}",
            left.handed_over.join(", ")
        );
    }
    for item in &left.not_ready {
        println!("{}", why_not(item));
    }
    for line in consequences(machine, &left.not_ready) {
        println!("{line}");
    }
    let back = "`herdr-scrum hub back` here says that it is back";
    if !left.not_ready.is_empty() {
        return;
    }
    if left.kept.is_empty() {
        println!("{machine} is away and can be disconnected now; {back}");
    } else {
        println!(
            "{machine} gets no new items; leave it on until it has finished {}; {back}",
            left.kept.join(", ")
        );
    }
}

/// Why an item still needs this computer, and how much of the work on it is safe.
fn why_not(item: &NotReady) -> String {
    let NotReady {
        name, main_machine, ..
    } = item;
    let why = match &item.why {
        Why::Offline(lasted) => {
            let lasted = format_lasted(*lasted);
            format!("not handed over: {main_machine} has been offline for {lasted}")
        }
        Why::TooOld => format!(
            "not handed over: herdr-scrum on {main_machine} is too old to know that a machine can \
             be away"
        ),
        Why::TimeIsUp => {
            format!("not handed over: {main_machine} has not taken it back within two minutes")
        }
        Why::NoHub(problem) => format!("not handed over: {problem}"),
        Why::NotStopped => format!(
            "taken back by {main_machine}, but stopping its agent here and saving what it has done \
             last has not worked yet"
        ),
        Why::NotSent(problem) => {
            let problem = problem.as_deref().map(|problem| format!(" ({problem})"));
            let problem = problem.unwrap_or_default();
            if item.is_taken_back {
                format!(
                    "taken back by {main_machine}, but the hub has not got the last of the work \
                     yet{problem}"
                )
            } else {
                format!("reported, but the hub has not got the report yet{problem}")
            }
        }
    };
    format!("{name}: {why}; {}", saved(item.saved))
}

fn saved(saved: Saved) -> String {
    match saved {
        Saved::AsOf(at) => format!("its work is saved as of {}", as_of(at)),
        Saved::AsReported => "its work is saved as it was last reported".to_string(),
        Saved::Nothing => "nothing of its work is saved outside this computer".to_string(),
        Saved::NotStarted => "no agent has started yet, so nothing can be lost".to_string(),
    }
}

/// What it means to disconnect this computer now, for all items that come to the same.
fn consequences(machine: &str, items: &[NotReady]) -> Vec<String> {
    let of = |is_one: &dyn Fn(&NotReady) -> bool| {
        let those: Vec<&NotReady> = items.iter().filter(|item| is_one(item)).collect();
        let join = |name: fn(&NotReady) -> &str| {
            let names: BTreeSet<&str> = those.iter().map(|item| name(item)).collect();
            names.into_iter().collect::<Vec<_>>().join(", ")
        };
        let names: Vec<&str> = those.iter().map(|item| &*item.name).collect();
        let keys = those.iter().map(|item| &*item.key).collect::<Vec<_>>();
        (!those.is_empty()).then(|| {
            (
                names.join(", "),
                keys.join(" "),
                join(|item| &item.main_machine),
            )
        })
    };
    let is_taken_back = |item: &NotReady| item.is_taken_back;
    let is_known = |item: &NotReady| !item.is_taken_back && item.told == Told::Sent;
    let is_too_old = |item: &NotReady| item.why == Why::TooOld;
    let mut lines = Vec::new();
    if let Some((names, _, _)) = of(&is_taken_back) {
        lines.push(format!(
            "If you disconnect now, another machine goes on with {names} from what is saved, and \
             the rest stays on {machine}."
        ));
    }
    if let Some((names, _, main_machines)) = of(&is_known) {
        lines.push(format!(
            "If you disconnect now, {main_machines} hands over {names} from what is saved as soon \
             as it is there. What is done here after that stays on {machine}."
        ));
    }
    if let Some((names, keys, main_machines)) = of(&is_too_old) {
        lines.push(format!(
            "If you disconnect now, {names} waits for {machine}. Update herdr-scrum on \
             {main_machines} and run this again, or run `herdr-scrum item take-back {keys}` there."
        ));
    }
    let is_unknown = |item: &NotReady| !item.is_taken_back && !is_known(item) && !is_too_old(item);
    if let Some((names, _, main_machines)) = of(&is_unknown) {
        lines.push(format!(
            "If you disconnect now, {names} waits for {machine}, unless you run `herdr-scrum hub \
             away {machine}` on {main_machines}: then another machine goes on from what is saved."
        ));
    }
    lines
}

fn not_told(names: &str, what: &str, why: Option<&str>) -> String {
    let why = why.map_or(String::new(), |why| format!(" ({why})"));
    format!(
        "{names} does not know yet that this computer {what}, and hears of it as soon as the hub \
         can be reached{why}"
    )
}

fn json(plan: &Leaving, left: &Left) -> serde_json::Value {
    let not_ready = left.not_ready.iter().map(|item| {
        let saved_as_of = match item.saved {
            Saved::AsOf(at) => Some(at.to_string()),
            Saved::AsReported | Saved::Nothing | Saved::NotStarted => None,
        };
        serde_json::json!({
            "item": item.name,
            "main_machine": item.main_machine,
            "reason": item.why.as_str(),
            "message": why_not(item),
            "taken_back": item.is_taken_back,
            "saved_as_of": saved_as_of,
        })
    });
    serde_json::json!({
        "machine": plan.machine,
        "main_machines": plan.main_machines,
        "not_told": left.untold,
        "can_disconnect": left.can_disconnect(),
        "handed_over": left.handed_over,
        "not_ready": not_ready.collect::<Vec<_>>(),
        "kept": left.kept,
        "in_review": plan.reported,
    })
}

pub(super) fn back(store: &mut Store, as_json: bool) -> anyhow::Result<()> {
    let back = come_back(store, &Config::load())?;
    if as_json {
        let json = serde_json::json!({
            "machine": back.machine,
            "told": back.told,
            "not_told": back.untold,
        });
        println!("{}", serde_json::to_string_pretty(&json)?);
    } else if !back.told.is_empty() {
        println!(
            "{} is back and gets items from {} again",
            back.machine,
            back.told.join(", ")
        );
    }
    if !back.untold.is_empty() {
        let (names, why) = (back.untold.join(", "), back.hub_problem.as_deref());
        eprintln!("warning: {}", not_told(&names, "is back", why));
        if !back.is_seen_to {
            eprintln!("warning: {TIMER_WARNING}");
        }
    }
    Ok(())
}
