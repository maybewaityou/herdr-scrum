//! `hub away` and `hub back` for the computer that they are run on.

use std::collections::{BTreeMap, BTreeSet};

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
                "These go on at another machine, which {main_machines} chooses if any can take \
                 them. Their agents here are stopped, and all that they have done is sent there \
                 first:"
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
        Why::NotHeardOf(since) => {
            let since = as_of(*since);
            format!("not handed over: {main_machine} has not been heard of since {since}")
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

/// What it means for an item to disconnect this computer now.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
enum Then {
    /// Another machine goes on with it, but the last of the work stays here.
    GoesOn,
    /// Its main machine knows that this computer leaves, or will once it is there.
    HandedOver,
    /// Its main machine is there and has had the time, but has not said why it leaves the item here.
    MayWait,
    /// Its main machine does not know what it was told.
    WaitsForUpdate,
    /// Its main machine does not know that this computer leaves.
    Waits,
}

impl Then {
    fn of(item: &NotReady) -> Self {
        match (&item.why, &item.told) {
            _ if item.is_taken_back => Self::GoesOn,
            (Why::TooOld, _) => Self::WaitsForUpdate,
            (Why::TimeIsUp, Told::Sent) => Self::MayWait,
            (_, Told::Sent) => Self::HandedOver,
            _ => Self::Waits,
        }
    }

    /// In words, for `items` that all come to this. If nothing `is_saved` of any of them, whoever
    /// gets them begins anew.
    fn text(self, is_saved: bool, machine: &str, items: &[&NotReady]) -> String {
        let names: Vec<&str> = items.iter().map(|item| &*item.name).collect();
        let names = names.join(", ");
        let main_machines: BTreeSet<&str> = items.iter().map(|item| &*item.main_machine).collect();
        let main = main_machines.into_iter().collect::<Vec<_>>().join(", ");
        let then = match (self, is_saved) {
            (Self::GoesOn, true) => format!(
                "another machine goes on with {names} from what is saved, and the rest stays on \
                 {machine}."
            ),
            (Self::GoesOn, false) => format!(
                "another machine begins {names} anew, and what was done here stays on {machine}."
            ),
            (Self::HandedOver, true) => format!(
                "{main} hands over {names} from what is saved as soon as it is there. What is \
                 done here after that stays on {machine}."
            ),
            (Self::HandedOver, false) => format!(
                "{main} hands over {names} as soon as it is there, and another machine begins \
                 anew. What is done here stays on {machine}."
            ),
            (Self::MayWait, true) => format!(
                "{names} will wait for {machine} if no other machine can go on with it. \
                 `herdr-scrum hub away {machine}` on {main} says whether that is so."
            ),
            (Self::MayWait, false) => format!(
                "{names} will wait for {machine} if no other machine can take it; one that can \
                 begins anew. `herdr-scrum hub away {machine}` on {main} says whether that is so."
            ),
            (Self::WaitsForUpdate, _) => {
                let keys: Vec<&str> = items.iter().map(|item| &*item.key).collect();
                let keys = keys.join(" ");
                let then = if is_saved {
                    "."
                } else {
                    ": then another machine begins anew."
                };
                format!(
                    "{names} will wait for {machine}. Update herdr-scrum on {main} and run this \
                     again, or run `herdr-scrum item take-back {keys}` there{then}"
                )
            }
            (Self::Waits, _) => {
                let then = if is_saved {
                    "goes on from what is saved"
                } else {
                    "begins anew"
                };
                format!(
                    "{names} will wait for {machine}, unless you run `herdr-scrum hub away \
                     {machine}` on {main}: then another machine {then}."
                )
            }
        };
        format!("If you disconnect now, {then}")
    }
}

/// What it means to disconnect this computer now, in one line for all items that come to the same.
fn consequences(machine: &str, items: &[NotReady]) -> Vec<String> {
    let mut groups: BTreeMap<(Then, bool), Vec<&NotReady>> = BTreeMap::new();
    for item in items {
        let group = (Then::of(item), !item.saved.is_nothing());
        groups.entry(group).or_default().push(item);
    }
    let texts = groups.into_iter();
    let texts = texts.map(|((then, is_saved), items)| then.text(is_saved, machine, &items));
    texts.collect()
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

#[cfg(test)]
mod tests {
    use jiff::{SignedDuration, Timestamp};

    use super::*;

    fn item(name: &str, why: Why, told: Told) -> NotReady {
        NotReady {
            name: name.to_string(),
            key: name.to_string(),
            main_machine: "mac".to_string(),
            is_taken_back: matches!(why, Why::NotStopped),
            why,
            told,
            saved: Saved::AsOf(Timestamp::UNIX_EPOCH),
        }
    }

    /// One of everything that can come of it.
    fn items() -> Vec<NotReady> {
        let offline = Why::Offline(SignedDuration::from_mins(12));
        let gone = Why::NoHub("no answer".to_string());
        vec![
            item("S-1", offline, Told::Sent),
            item("S-2", gone.clone(), Told::NotYet),
            item("S-3", Why::NotHeardOf(Timestamp::UNIX_EPOCH), Told::Sent),
            item("S-4", Why::NotStopped, Told::Sent),
            item("S-5", Why::TimeIsUp, Told::Sent),
            item("S-6", Why::TooOld, Told::NotUnderstood),
            // The board is not shared any more.
            item("S-7", gone, Told::Refused("no such board".to_string())),
            item("S-8", Why::TooOld, Told::NotUnderstood),
        ]
    }

    #[test]
    fn it_says_once_what_disconnecting_comes_to_for_several_items() {
        assert_eq!(
            consequences("mini", &items()),
            [
                "If you disconnect now, another machine goes on with S-4 from what is saved, and \
                 the rest stays on mini.",
                "If you disconnect now, mac hands over S-1, S-3 from what is saved as soon as it \
                 is there. What is done here after that stays on mini.",
                "If you disconnect now, S-5 will wait for mini if no other machine can go on with \
                 it. `herdr-scrum hub away mini` on mac says whether that is so.",
                "If you disconnect now, S-6, S-8 will wait for mini. Update herdr-scrum on mac \
                 and run this again, or run `herdr-scrum item take-back S-6 S-8` there.",
                "If you disconnect now, S-2, S-7 will wait for mini, unless you run `herdr-scrum \
                 hub away mini` on mac: then another machine goes on from what is saved.",
            ]
        );
    }

    #[test]
    fn nobody_goes_on_from_what_is_saved_if_that_is_nothing() {
        for saved in [Saved::Nothing, Saved::NotStarted] {
            let items: Vec<NotReady> = { items().into_iter() }
                .map(|item| NotReady { saved, ..item })
                .collect();
            assert_eq!(
                consequences("mini", &items),
                [
                    "If you disconnect now, another machine begins S-4 anew, and what was done \
                     here stays on mini.",
                    "If you disconnect now, mac hands over S-1, S-3 as soon as it is there, and \
                     another machine begins anew. What is done here stays on mini.",
                    "If you disconnect now, S-5 will wait for mini if no other machine can take \
                     it; one that can begins anew. `herdr-scrum hub away mini` on mac says \
                     whether that is so.",
                    "If you disconnect now, S-6, S-8 will wait for mini. Update herdr-scrum on \
                     mac and run this again, or run `herdr-scrum item take-back S-6 S-8` there: \
                     then another machine begins anew.",
                    "If you disconnect now, S-2, S-7 will wait for mini, unless you run \
                     `herdr-scrum hub away mini` on mac: then another machine begins anew.",
                ]
            );
        }

        // Of two that wait for the same, only one is saved.
        let mut items = items();
        items.retain(|item| ["S-1", "S-3"].contains(&&*item.name));
        items[0].saved = Saved::Nothing;
        let [anew, goes_on] = &consequences("mini", &items)[..] else {
            panic!("one line for each");
        };
        assert!(
            anew.contains("mac hands over S-1 as soon as it is there"),
            "{anew}"
        );
        assert!(
            goes_on.contains("mac hands over S-3 from what is saved"),
            "{goes_on}"
        );
    }

    #[test]
    fn a_main_machine_that_has_not_come_is_not_said_to_have_left_the_item() {
        let since: Timestamp = "2026-12-29T12:00:00Z".parse().expect("a time");
        let said = why_not(&item("S-1", Why::NotHeardOf(since), Told::Sent));
        let expected = format!(
            "S-1: not handed over: mac has not been heard of since {}; its work is saved as of ",
            as_of(since)
        );
        assert!(said.starts_with(&expected), "{said}");
    }
}
