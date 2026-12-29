//! Which Machines get new items: the human can exclude one in the settings of the Main Machine
//! (`[machines.NAME] assign = false`), or [send it away](super::away) for a while.
//!
//! The store does not know the settings. So whoever assigns an item, or starts one, asks here
//! first. What is at work on an Excluded Machine already goes on: it is reported, returned for
//! Rework and taken back as everywhere else.

use std::collections::BTreeSet;

use jiff::{SignedDuration, Timestamp};

use super::planner::SprintPlan;
use super::refusal::Refusal;
use crate::config::Config;
use crate::domain::{Board, HubLink, Item};
use crate::store::{ItemEdit, Store, StoreError};

/// Refuse to assign an item, which is assigned to `from`, to an Excluded Machine, or to one that
/// is away. If it is assigned to that already, nothing changes.
pub fn guard_assignable(
    store: &Store,
    config: &Config,
    from: Option<&str>,
    to: Option<&str>,
) -> anyhow::Result<()> {
    let to = to.map(str::trim);
    let Some(machine) = to.filter(|machine| from != Some(machine)) else {
        return Ok(());
    };
    if !config.machine(machine).assign {
        let machine = machine.to_string();
        return Err(Refusal::MachineExcluded { machine }.into());
    }
    if let Some(lasted) = away_for(store.hub()?.as_ref(), machine) {
        let machine = machine.to_string();
        return Err(Refusal::MachineAway { machine, lasted }.into());
    }
    Ok(())
}

/// For how long the Machine has been away, if it is.
fn away_for(link: Option<&HubLink>, machine: &str) -> Option<SignedDuration> {
    let away = link?.away(machine)?;
    // The clock may have been set back.
    Some(Timestamp::now().duration_since(away.since)).map(|lasted| lasted.max(SignedDuration::ZERO))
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
        let item = store.get_item(board.id, key)?;
        let from = item.as_ref().and_then(|item| item.machine.as_deref());
        guard_assignable(store, config, from, machine)?;
    }
    Ok(store.assign_items(board.id, keys, machine)?)
}

/// Save an item that the human has edited, who may have assigned it as well.
pub fn update_item(
    store: &mut Store,
    board: &Board,
    config: &Config,
    key: &str,
    edit: &ItemEdit,
) -> anyhow::Result<Item> {
    if let Some(to) = &edit.machine {
        let item = store.get_item(board.id, key)?;
        let from = item.as_ref().and_then(|item| item.machine.as_deref());
        guard_assignable(store, config, from, to.as_deref())?;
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
        guard_assignable(store, config, None, item.machine.as_deref())?;
    }
    for reused in &reused {
        let item = store.get_item(board.id, &reused.key)?;
        let from = item.as_ref().and_then(|item| item.machine.as_deref());
        guard_assignable(store, config, from, reused.machine.as_deref())?;
    }
    Ok(())
}

/// The Machines that a plan can name: those that the board knows, without the excluded ones and
/// those that are away.
pub fn assignable_machines(
    store: &Store,
    board: &Board,
    config: &Config,
) -> Result<BTreeSet<String>, StoreError> {
    let mut machines = store.known_machines(board.id)?;
    let link = store.hub()?;
    let is_away = |name: &str| away_for(link.as_ref(), name).is_some();
    machines.retain(|name| config.machine(name).assign && !is_away(name));
    Ok(machines)
}

/// Refuse to start the item `key` on `machine` if that is excluded.
pub(super) fn guard_start_on(config: &Config, key: &str, machine: &str) -> Result<(), Refusal> {
    if config.machine(machine).assign {
        return Ok(());
    }
    let (key, machine) = (key.to_string(), machine.to_string());
    Err(Refusal::StartExcluded { key, machine })
}

/// Refuse to start the item `key` on `machine` while that is away. One that waits for it in the
/// Start Queue goes on waiting.
pub(super) fn guard_not_away(link: &HubLink, key: &str, machine: &str) -> Result<(), Refusal> {
    let Some(lasted) = away_for(Some(link), machine) else {
        return Ok(());
    };
    let (key, machine) = (key.to_string(), machine.to_string());
    Err(Refusal::StartAway {
        key,
        machine,
        lasted,
    })
}

/// The name of this computer if it is excluded itself. Without a connection to the Hub it has
/// none.
pub(super) fn excluded_here(store: &Store, config: &Config) -> Result<Option<String>, StoreError> {
    let name = store.hub()?.map(|hub| hub.name);
    Ok(name.filter(|name| !config.machine(name).assign))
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
    fn a_machine_that_is_away_gets_no_items_until_it_is_back() {
        let (mut store, board, config) = demo();
        let first = ["S-1".to_string()];
        assign_items(&mut store, &board, &config, &first, Some("air")).expect("assign");
        for keep in [false, true] {
            store.send_away("m_air", keep, "claude").expect("away");
            let both = ["S-1", "S-2"].map(str::to_string);
            let refused = assign_items(&mut store, &board, &config, &both, Some("air"));
            let why = "air has been away for 0m and gets no new items";
            assert_eq!(refused.expect_err("away").to_string(), why);
            assert_eq!(machine(&store, &board, "S-2"), None);
            let kept = assign_items(&mut store, &board, &config, &first, Some("air"));
            kept.expect("it stays as it is");
            let names = assignable_machines(&store, &board, &config).expect("machines");
            assert!(!names.contains("air"), "{names:?}");
        }
        store.is_back("m_air").expect("back");
        let second = ["S-2".to_string()];
        assign_items(&mut store, &board, &config, &second, Some("air")).expect("assign");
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
            names.into_iter().collect::<Vec<_>>(),
            ["air", "mini", "studio"]
        );
    }
}
