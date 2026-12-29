//! Which Machines get which new items: in the settings of the Main Machine, the human can exclude
//! one (`[machines.NAME] assign = false`), or say how hard its items may be (`max_difficulty`).
//!
//! The store does not know the settings. So whoever assigns an item, or starts one, asks here
//! first. What is at work on a Machine already goes on, whatever the settings say now and however
//! hard the item has become: it is reported, returned for Rework and taken back as everywhere
//! else.

use std::collections::BTreeMap;

use super::planner::SprintPlan;
use super::refusal::Refusal;
use crate::config::Config;
use crate::domain::{Board, Difficulty, Item, NewItem};
use crate::store::{ItemEdit, Store, StoreError};

/// Refuse to create an item that is assigned to a Machine which does not take it.
pub fn guard_new_item(config: &Config, new: &NewItem) -> Result<(), Refusal> {
    match new.machine.as_deref().map(str::trim) {
        Some(machine) => {
            let title = format!("\"{}\"", new.title.trim());
            guard_takes(config, &title, new.difficulty, machine)
        }
        None => Ok(()),
    }
}

/// Refuse to assign the `item`, which has this `difficulty` from then on, to a Machine that does
/// not take it. If it is assigned to that already, nothing changes.
fn guard_assignable(
    config: &Config,
    item: &Item,
    difficulty: Option<Difficulty>,
    to: Option<&str>,
) -> Result<(), Refusal> {
    match to.map(str::trim) {
        Some(machine) if item.machine.as_deref() != Some(machine) => {
            guard_takes(config, &item.key, difficulty, machine)
        }
        _ => Ok(()),
    }
}

/// Whether a Machine takes an item of this difficulty, or without any, that nobody has worked on
/// there. The `item` is what a refusal calls it.
fn guard_takes(
    config: &Config,
    item: &str,
    difficulty: Option<Difficulty>,
    machine: &str,
) -> Result<(), Refusal> {
    if !config.machine(machine).assign {
        let machine = machine.to_string();
        return Err(Refusal::MachineExcluded { machine });
    }
    guard_difficulty(config, item, difficulty, machine)
}

fn guard_difficulty(
    config: &Config,
    item: &str,
    difficulty: Option<Difficulty>,
    machine: &str,
) -> Result<(), Refusal> {
    match config.machine(machine).max_difficulty {
        Some(limit) if !difficulty.unwrap_or_default().is_within(Some(limit)) => {
            Err(Refusal::TooHard {
                item: item.to_string(),
                difficulty,
                machine: machine.to_string(),
                limit,
            })
        }
        _ => Ok(()),
    }
}

/// Assign the items to `machine`, or to none: all of them, or none if one is refused.
pub fn assign_items(
    store: &mut Store,
    board: &Board,
    config: &Config,
    keys: &[String],
    machine: Option<&str>,
) -> anyhow::Result<()> {
    for key in keys {
        if let Some(item) = store.get_item(board.id, key)? {
            guard_assignable(config, &item, item.difficulty, machine)?;
        }
    }
    Ok(store.assign_items(board.id, keys, machine)?)
}

/// Copy the item `key` to the board `to`. The copy is a new item. If the Machine of the other one
/// does not take it, it is assigned to none, and the refusal says why.
pub fn copy_item(
    store: &mut Store,
    config: &Config,
    from: &Board,
    to: &Board,
    key: &str,
) -> anyhow::Result<(Item, Option<Refusal>)> {
    let item = store.get_item(from.id, key)?;
    let refusal = item.and_then(|item| {
        let machine = item.machine.as_deref()?;
        guard_takes(config, &item.key, item.difficulty, machine).err()
    });
    let copy = match refusal {
        Some(_) => store.copy_item_unassigned(from.id, to.id, key)?,
        None => store.transfer_item(from.id, to.id, key, true)?,
    };
    Ok((copy, refusal))
}

/// Save an item that the human has edited, who may have assigned it as well.
pub fn update_item(
    store: &mut Store,
    board: &Board,
    config: &Config,
    key: &str,
    edit: &ItemEdit,
) -> anyhow::Result<Item> {
    if let Some(to) = &edit.machine
        && let Some(item) = store.get_item(board.id, key)?
    {
        guard_assignable(config, &item, edit.difficulty, to.as_deref())?;
    }
    Ok(store.update_item(board.id, key, edit)?)
}

/// Whether the items of a plan can go to the Machines that it names, before anything of it is
/// written.
pub fn guard_plan_machines(
    store: &Store,
    board: &Board,
    config: &Config,
    plan: &SprintPlan,
) -> anyhow::Result<()> {
    let (new, reused) = (plan.new_items(), plan.reused_items());
    store.guard_plan_machines(board.id, &new, &reused)?;
    for item in &new {
        guard_new_item(config, item)?;
    }
    for reused in &reused {
        if let Some(item) = store.get_item(board.id, &reused.key)? {
            let difficulty = reused.difficulty.unwrap_or(item.difficulty);
            guard_assignable(config, &item, difficulty, reused.machine.as_deref())?;
        }
    }
    Ok(())
}

/// The Machines that a plan can name, each with its Difficulty Limit: those that the board knows,
/// without the excluded ones.
pub fn assignable_machines(
    store: &Store,
    board: &Board,
    config: &Config,
) -> Result<BTreeMap<String, Option<Difficulty>>, StoreError> {
    let known = store.known_machines(board.id)?.into_iter();
    let machines = known.filter_map(|name| {
        let settings = config.machine(&name);
        settings.assign.then_some((name, settings.max_difficulty))
    });
    Ok(machines.collect())
}

/// Refuse to start the `item` on `machine` if that is excluded, or only takes easier ones.
pub(super) fn guard_start_on(config: &Config, item: &Item, machine: &str) -> Result<(), Refusal> {
    if !config.machine(machine).assign {
        let (key, machine) = (item.key.clone(), machine.to_string());
        return Err(Refusal::StartExcluded { key, machine });
    }
    guard_difficulty(config, &item.key, item.difficulty, machine)
}

#[cfg(test)]
mod tests {
    use super::*;

    use crate::domain::NewItem;
    use crate::service::moves::tests::new_item;
    use crate::service::parse_plan;
    use crate::store::connect_to_sample_hub;

    /// S-1 is assigned to `vps`, which was excluded since, and S-2 to none.
    fn demo() -> (Store, Board, Config) {
        let mut store = Store::open_in_memory().expect("store");
        let board = store.get_or_create_board("demo", "Demo", None);
        let board = board.expect("board");
        connect_to_sample_hub(&mut store);
        for machine in [Some("vps"), None] {
            let new = NewItem {
                machine: machine.map(str::to_string),
                ..new_item("work")
            };
            store.create_item(board.id, &new, None).expect("item");
        }
        let settings = "[machines.vps]\nassign = false\n[machines.air]\npriority = 1\n";
        (store, board, toml::from_str(settings).expect("config"))
    }

    fn machine(store: &Store, board: &Board, key: &str) -> Option<String> {
        let item = store.get_item(board.id, key).expect("get").expect("item");
        item.machine
    }

    const WHY: &str = "vps gets no new items: `[machines.vps] assign = false` in config.toml";

    #[test]
    fn an_excluded_machine_gets_no_items_and_keeps_those_that_it_has() {
        let (mut store, board, config) = demo();
        let both = ["S-1", "S-2"].map(str::to_string);
        let refused = assign_items(&mut store, &board, &config, &both, Some("vps"));
        assert_eq!(refused.expect_err("excluded").to_string(), WHY);
        assert_eq!(machine(&store, &board, "S-2"), None);
        let kept = assign_items(&mut store, &board, &config, &both[..1], Some("vps"));
        kept.expect("it stays as it is");

        // A lower or higher priority is no reason to refuse anything.
        for to in [Some("air"), None] {
            let assigned = assign_items(&mut store, &board, &config, &both, to);
            assigned.expect("assign");
            assert_eq!(machine(&store, &board, "S-1").as_deref(), to);
        }
        let back = assign_items(&mut store, &board, &config, &both[..1], Some("vps"));
        assert_eq!(back.expect_err("it had left").to_string(), WHY);
        // Without the setting, everything is as ever.
        let config = Config::default();
        assign_items(&mut store, &board, &config, &both, Some("vps")).expect("assign");
    }

    #[test]
    fn a_plan_cannot_name_an_excluded_machine() {
        let (store, board, config) = demo();
        let guard = |item: &str| {
            let plan = parse_plan(&format!(r#"{{"items":[{item}]}}"#), 14).expect("plan");
            let guarded = guard_plan_machines(&store, &board, &config, &plan);
            guarded.map_err(|error| error.to_string())
        };
        let refused = Err(WHY.to_string());
        assert_eq!(guard(r#"{"title":"a","machine":"vps"}"#), refused);
        assert_eq!(
            guard(r#"{"existing_key":"S-2","title":"b","machine":"vps"}"#),
            refused
        );
        for item in [
            r#"{"title":"a","machine":"air"}"#,
            r#"{"title":"a"}"#,
            r#"{"existing_key":"S-1","title":"b","machine":"vps"}"#,
        ] {
            assert_eq!(guard(item), Ok(()), "{item}");
        }
        let names = assignable_machines(&store, &board, &config).expect("machines");
        assert_eq!(
            names.into_keys().collect::<Vec<_>>(),
            ["air", "mini", "studio"]
        );
    }

    /// `vps` takes items up to medium, and `air` easy ones only.
    fn limited() -> Config {
        let settings = "[machines.vps]\nmax_difficulty = \"medium\"\n\
                        [machines.air]\nmax_difficulty = \"easy\"\n";
        toml::from_str(settings).expect("config")
    }

    fn too_hard(item: &str, rating: &str, machine: &str, limit: &str) -> String {
        format!(
            "{item} is {rating}, and {machine} only takes items up to {limit}: \
             `[machines.{machine}] max_difficulty = \"{limit}\"` in config.toml; change the \
             difficulty of the item or this setting, or choose another machine"
        )
    }

    #[test]
    fn a_machine_with_a_limit_gets_no_harder_items() {
        let (mut store, board, _) = demo();
        let config = limited();
        let edit = |store: &mut Store, difficulty, machine: &str| {
            let item = store.get_item(board.id, "S-2").expect("get");
            let item = item.expect("item");
            let edit = ItemEdit {
                title: item.title,
                kind: item.kind,
                priority: item.priority,
                points: item.points,
                difficulty,
                description: item.description,
                acceptance: item.acceptance,
                labels: item.labels,
                external_ref: item.external_ref,
                due_on: None,
                estimate_minutes: None,
                spent_minutes: None,
                machine: Some(Some(machine.to_string())),
            };
            let updated = update_item(store, &board, &config, "S-2", &edit);
            updated.map(|_| ()).map_err(|error| error.to_string())
        };
        // Nobody has said how hard S-2 is.
        let second = ["S-2".to_string()];
        let refused = assign_items(&mut store, &board, &config, &second, Some("air"));
        assert_eq!(
            refused.expect_err("too hard").to_string(),
            too_hard("S-2", "medium by default", "air", "easy")
        );
        assign_items(&mut store, &board, &config, &second, Some("vps")).expect("medium");

        // What the item will be counts, not what it was.
        let easy = Some(Difficulty::Easy);
        assert_eq!(edit(&mut store, easy, "air"), Ok(()));
        let hard = Some(Difficulty::Hard);
        assert_eq!(
            edit(&mut store, hard, "vps"),
            Err(too_hard("S-2", "hard", "vps", "medium"))
        );
        // It stays where it is, as with an Excluded Machine. The start is refused then.
        assert_eq!(edit(&mut store, hard, "air"), Ok(()));
        let item = store.get_item(board.id, "S-2").expect("get").expect("item");
        assert_eq!(item.machine.as_deref(), Some("air"));
        let start = |machine| guard_start_on(&config, &item, machine).map_err(|it| it.to_string());
        assert_eq!(start("air"), Err(too_hard("S-2", "hard", "air", "easy")));
        assert_eq!(start("mini"), Ok(()));
        assert_eq!(guard_start_on(&Config::default(), &item, "air"), Ok(()));
    }

    #[test]
    fn new_items_and_plans_keep_to_the_limits() {
        let (store, board, _) = demo();
        let config = limited();
        let guard = |item: &str| {
            let plan = parse_plan(&format!(r#"{{"items":[{item}]}}"#), 14).expect("plan");
            let guarded = guard_plan_machines(&store, &board, &config, &plan);
            guarded.map_err(|error| error.to_string())
        };
        assert_eq!(
            guard(r#"{"title":"a","machine":"vps","difficulty":"hard"}"#),
            Err(too_hard("\"a\"", "hard", "vps", "medium"))
        );
        // The difficulty that the plan gives it, or else the one that it has.
        let reused = r#"{"existing_key":"S-2","title":"b","machine":"air""#;
        assert_eq!(
            guard(&format!("{reused}}}")),
            Err(too_hard("S-2", "medium by default", "air", "easy"))
        );
        assert_eq!(guard(&format!(r#"{reused},"difficulty":"easy"}}"#)), Ok(()));
        assert_eq!(
            guard(r#"{"title":"a","machine":"mini","difficulty":"hard"}"#),
            Ok(())
        );
        let names = assignable_machines(&store, &board, &config).expect("machines");
        assert_eq!(names["vps"], Some(Difficulty::Medium));
        assert_eq!(names["mini"], None);
    }

    #[test]
    fn a_copy_is_not_assigned_to_a_machine_that_does_not_take_it() {
        let (mut store, board, excluded) = demo();
        let other = store.get_or_create_board("other", "Other", None);
        let other = other.expect("board");
        for (config, machine, why) in [
            (excluded, None, Some(WHY.to_string())),
            (limited(), Some("vps"), None),
            (
                toml::from_str("[machines.vps]\nmax_difficulty = \"easy\"\n").expect("config"),
                None,
                Some(too_hard("S-1", "medium by default", "vps", "easy")),
            ),
        ] {
            let copied = copy_item(&mut store, &config, &board, &other, "S-1");
            let (copy, refusal) = copied.expect("copy");
            assert_eq!(copy.machine.as_deref(), machine);
            assert_eq!(refusal.map(|refusal| refusal.to_string()), why);
        }
        let first = machine(&store, &board, "S-1");
        assert_eq!(first.as_deref(), Some("vps"), "the other one stays");
    }
}
