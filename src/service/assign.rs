//! Which Machines get which new items: in the settings of the Main Machine, the human can exclude
//! one (`[machines.NAME] assign = false`), or say how hard its items may be (`max_difficulty`).
//! And they can [send one away](super::away) for a while.
//!
//! The store does not know the settings. So whoever assigns an item, or starts one, asks here
//! first. What is at work on a Machine already goes on, whatever the settings say now and however
//! hard the item has become: it is reported, returned for Rework and taken back as everywhere
//! else.

use std::collections::BTreeMap;

use jiff::{SignedDuration, Timestamp};

use super::planner::SprintPlan;
use super::refusal::Refusal;
use super::warnings;
use crate::config::Config;
use crate::domain::{Board, Difficulty, HubLink, Item, ItemEdit, Message, NewItem, Status};
use crate::store::{Store, StoreError};

/// Refuse to create an item that is assigned to a Machine which does not take it.
pub fn guard_new_item(store: &Store, config: &Config, new: &NewItem) -> anyhow::Result<()> {
    if let Some(machine) = new.machine.as_deref().map(str::trim) {
        let title = format!("\"{}\"", new.title.trim());
        guard_takes(store, config, &title, new.difficulty, machine)?;
    }
    Ok(())
}

/// Refuse to assign the `item`, which has this `difficulty` from then on, to a Machine that does
/// not take it. If it is assigned to that already, nothing changes; if it only was
/// [started there](Store::is_started_here), it is not.
fn guard_assignable(
    store: &Store,
    config: &Config,
    item: &Item,
    difficulty: Option<Difficulty>,
    to: Option<&str>,
) -> anyhow::Result<()> {
    match to.map(str::trim) {
        Some(machine)
            if item.machine.as_deref() != Some(machine) || store.is_started_here(item)? =>
        {
            guard_takes(store, config, &item.key, difficulty, machine)
        }
        _ => Ok(()),
    }
}

fn guard_takes(
    store: &Store,
    config: &Config,
    item: &str,
    difficulty: Option<Difficulty>,
    machine: &str,
) -> anyhow::Result<()> {
    match why_not_taken(store, config, item, difficulty, machine)? {
        Some(refusal) => Err(refusal.into()),
        None => Ok(()),
    }
}

/// Why a Machine does not take an item of this difficulty, or without any, that nobody has worked
/// on there. `None` if it does. The `item` is what a refusal calls it.
fn why_not_taken(
    store: &Store,
    config: &Config,
    item: &str,
    difficulty: Option<Difficulty>,
    machine: &str,
) -> Result<Option<Refusal>, StoreError> {
    if !config.machine(machine).assign {
        let machine = machine.to_string();
        return Ok(Some(Refusal::MachineExcluded { machine }));
    }
    if let Some(lasted) = away_for(store.hub()?.as_ref(), machine) {
        let machine = machine.to_string();
        return Ok(Some(Refusal::MachineAway { machine, lasted }));
    }
    Ok(guard_difficulty(config, item, difficulty, machine).err())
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
        if let Some(item) = store.get_item(board.id, key)? {
            guard_assignable(store, config, &item, item.difficulty, machine)?;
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
    let refusal = match item
        .as_ref()
        .and_then(|item| Some((item, item.machine.as_deref()?)))
    {
        // The copy has no Machine, and nobody has asked for one.
        Some((item, _)) if store.is_started_here(item)? => None,
        Some((item, machine)) => why_not_taken(store, config, &item.key, item.difficulty, machine)?,
        None => None,
    };
    let copy = match refusal {
        Some(_) => store.copy_item_unassigned(from.id, to.id, key)?,
        None => store.transfer_item(from.id, to.id, key, true)?,
    };
    Ok((copy, refusal))
}

/// An item that the human has edited, as it is now.
#[derive(Debug)]
pub struct EditedItem {
    pub item: Item,
    /// See [`too_hard_by_now`].
    pub warning: Option<Message>,
}

/// Save what the human has changed of an item, who may have assigned it as well. `caller_pane` is
/// the Herdr pane that the request comes from, see [`Store::update_item`].
pub fn update_item(
    store: &mut Store,
    board: &Board,
    config: &Config,
    key: &str,
    edit: &ItemEdit,
    caller_pane: Option<&str>,
) -> anyhow::Result<EditedItem> {
    save_edit(store, config, board.id, key, edit, |store| {
        store.update_item(board.id, key, edit, caller_pane)
    })
}

/// The same for a human who began some time ago, when the item was as in `seen`: see
/// [`Store::update_item_since`].
pub(super) fn update_item_since(
    store: &mut Store,
    config: &Config,
    seen: &Item,
    edit: &ItemEdit,
    caller_pane: Option<&str>,
) -> anyhow::Result<EditedItem> {
    save_edit(store, config, seen.board_id, &seen.key, edit, |store| {
        store.update_item_since(seen, edit, caller_pane)
    })
}

fn save_edit(
    store: &mut Store,
    config: &Config,
    board_id: i64,
    key: &str,
    edit: &ItemEdit,
    write: impl FnOnce(&mut Store) -> Result<Item, StoreError>,
) -> anyhow::Result<EditedItem> {
    let before = store.get_item(board_id, key)?;
    if let (Some(to), Some(item)) = (&edit.machine, &before) {
        let difficulty = edit.difficulty.unwrap_or(item.difficulty);
        guard_assignable(store, config, item, difficulty, to.as_deref())?;
    }
    let item = write(store)?;
    let warning = match &before {
        Some(before) => too_hard_by_now(store, config, before, &item)?,
        None => None,
    };
    Ok(EditedItem { item, warning })
}

/// That the item, as it is `now`, cannot be started on its Machine any more, because the human has
/// changed its difficulty. They would only hear of it when they start it. `None` once somebody has
/// started it: that goes on, however hard it is.
pub fn too_hard_by_now(
    store: &Store,
    config: &Config,
    before: &Item,
    now: &Item,
) -> Result<Option<Message>, StoreError> {
    let Some(machine) = now.machine.as_deref() else {
        return Ok(None);
    };
    let has_changed = before.difficulty != now.difficulty;
    if !has_changed || !matches!(now.status, Status::Backlog | Status::Ready) {
        return Ok(None);
    }
    let Err(Refusal::TooHard { limit, .. }) =
        guard_difficulty(config, &now.key, now.difficulty, machine)
    else {
        return Ok(None);
    };
    let queued = store.queued_start(now)?;
    if queued.is_some_and(|queued| queued.is_starting()) || store.open_dispatch(now.id)?.is_some() {
        return Ok(None);
    }
    let warning = warnings::too_hard_by_now(&now.key, now.difficulty, machine, limit);
    Ok(Some(warning))
}

/// The warnings that a plan gives once it is written: what changes the difficulty of a reused
/// item on a Machine that only takes easier ones, and points in the plan that a reused item does
/// not take because it keeps the points it has on the board. See [`too_hard_by_now`]. Nothing is
/// written, so a dry run can ask as well.
pub fn plan_warnings(
    store: &Store,
    board: &Board,
    config: &Config,
    plan: &SprintPlan,
) -> Result<Vec<Message>, StoreError> {
    let mut warnings = Vec::new();
    for item in &plan.items {
        let Some(key) = item.existing_key.as_deref() else {
            continue;
        };
        let Some(before) = store.get_item(board.id, key)? else {
            continue;
        };
        let mut now = before.clone();
        if let Some(difficulty) = item.difficulty {
            now.difficulty = difficulty;
        }
        if let Some(machine) = item.machine.as_deref() {
            now.machine = Some(machine.to_string());
        }
        if let Some(warning) = too_hard_by_now(store, config, &before, &now)? {
            warnings.push(warning);
        }
        if let Some(planned) = item.points
            && Some(planned) != before.points
        {
            warnings.push(warnings::plan_points_ignored(
                &before.key,
                before.points,
                planned,
            ));
        }
    }
    Ok(warnings)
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
        guard_new_item(store, config, item)?;
    }
    for reused in &reused {
        if let Some(item) = store.get_item(board.id, &reused.key)? {
            let difficulty = reused.difficulty.unwrap_or(item.difficulty);
            guard_assignable(store, config, &item, difficulty, reused.machine.as_deref())?;
        }
    }
    Ok(())
}

/// The Machines that a plan can name, each with its Difficulty Limit: those that the board knows,
/// without the excluded ones and those that are away.
pub fn assignable_machines(
    store: &Store,
    board: &Board,
    config: &Config,
) -> Result<BTreeMap<String, Option<Difficulty>>, StoreError> {
    let link = store.hub()?;
    let is_away = |name: &str| away_for(link.as_ref(), name).is_some();
    let known = store.known_machines(board.id)?.into_iter();
    let machines = known.filter(|name| !is_away(name)).filter_map(|name| {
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

#[cfg(test)]
mod tests {
    use super::*;

    use crate::domain::NewItem;
    use crate::service::edit::{parse_template, render_template};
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

    /// Under a minute, the refusal counts seconds.
    fn assert_away_in_seconds(why: impl std::fmt::Display, machine: &str) {
        let why = why.to_string();
        let rest = why
            .strip_prefix(&format!("{machine} has been away for "))
            .unwrap_or_else(|| panic!("{why}"));
        let seconds = rest
            .strip_suffix("s and gets no new items")
            .unwrap_or_else(|| panic!("{why}"));
        assert!(
            !seconds.is_empty() && seconds.chars().all(|it| it.is_ascii_digit()),
            "{why}"
        );
        assert!(
            seconds.parse::<u64>().expect("seconds") < 60,
            "not under a minute: {why}"
        );
    }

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
            store.send_away("m_air", keep, &[], "claude").expect("away");
            let both = ["S-1", "S-2"].map(str::to_string);
            let refused = assign_items(&mut store, &board, &config, &both, Some("air"));
            assert_away_in_seconds(refused.expect_err("away"), "air");
            assert_eq!(machine(&store, &board, "S-2"), None);
            let kept = assign_items(&mut store, &board, &config, &first, Some("air"));
            kept.expect("it stays as it is");
            let names = assignable_machines(&store, &board, &config).expect("machines");
            assert!(!names.contains_key("air"), "{names:?}");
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
            let edit = ItemEdit {
                difficulty: Some(difficulty),
                machine: Some(Some(machine.to_string())),
                ..ItemEdit::default()
            };
            let updated = update_item(store, &board, &config, "S-2", &edit, None);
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

    /// S-1 is assigned to `vps`, which takes items up to medium.
    #[test]
    fn the_human_hears_that_an_item_has_become_too_hard_for_its_machine() {
        let (mut store, board, _) = demo();
        let config = limited();
        let edit = |store: &mut Store, change: &dyn Fn(&mut ItemEdit)| {
            let item = store.get_item(board.id, "S-1").expect("get").expect("item");
            let mut edit = parse_template(&render_template(&item)).expect("template");
            change(&mut edit);
            let edited = update_item(store, &board, &config, "S-1", &edit, None).expect("saved");
            (
                edited.item.difficulty,
                edited.warning.map(|it| it.to_string()),
            )
        };
        let set = |store: &mut Store, difficulty| {
            let edited = edit(store, &|edit| edit.difficulty = Some(difficulty));
            assert_eq!(edited.0, difficulty, "it is saved in any case");
            edited.1
        };
        let (easy, hard) = (Some(Difficulty::Easy), Some(Difficulty::Hard));
        let warning = |machine: &str, rating: &str, limit: &str| {
            Some(format!(
                "S-1 is {rating} now, and {machine} only takes items up to {limit}: \
                 `[machines.{machine}] max_difficulty = \"{limit}\"` in config.toml; it cannot be \
                 started there unless you change its difficulty or this setting, or assign it to \
                 another machine"
            ))
        };
        assert_eq!(set(&mut store, hard), warning("vps", "hard", "medium"));
        // Only the difficulty is a reason to say so, and not what it was before.
        let renamed = edit(&mut store, &|edit| {
            edit.title = Some("other work".to_string())
        });
        assert_eq!(renamed, (hard, None));
        assert_eq!(set(&mut store, None), None);
        assert_eq!(set(&mut store, easy), None);

        // The other one takes it, or takes even less.
        let elsewhere = edit(&mut store, &|edit| {
            edit.machine = Some(Some("mini".to_string()));
            edit.difficulty = Some(hard);
        });
        assert_eq!(elsewhere, (hard, None));
        let easy_on_air = edit(&mut store, &|edit| {
            edit.machine = Some(Some("air".to_string()));
            edit.difficulty = Some(easy);
        });
        assert_eq!(easy_on_air, (easy, None));
        assert_eq!(
            set(&mut store, None),
            warning("air", "medium by default", "easy")
        );
        let nobody = edit(&mut store, &|edit| {
            edit.machine = Some(None);
            edit.difficulty = Some(hard);
        });
        assert_eq!(nobody, (hard, None));
    }

    /// This computer, `mini`, takes easy items only. Its items are Ready until somebody starts them.
    #[test]
    fn what_somebody_works_on_already_may_become_as_hard_as_it_is() {
        let (mut store, board, _) = demo();
        let settings = "[machines.mini]\nmax_difficulty = \"easy\"\n";
        let config: Config = toml::from_str(settings).expect("config");
        let first = ["S-1".to_string()];
        assign_items(&mut store, &board, &Config::default(), &first, Some("mini")).expect("assign");
        let mut warns = |status: Option<Status>| {
            if let Some(status) = status {
                store.move_item(board.id, "S-1", status).expect("move");
            }
            let warnings = [Difficulty::Easy, Difficulty::Hard].map(|difficulty| {
                let item = store.get_item(board.id, "S-1").expect("get").expect("item");
                let mut edit = parse_template(&render_template(&item)).expect("template");
                edit.difficulty = Some(Some(difficulty));
                let edited = update_item(&mut store, &board, &config, "S-1", &edit, None);
                edited.expect("saved").warning.is_some()
            });
            assert!(!warnings[0], "it takes easy ones");
            warnings[1]
        };
        assert!(warns(None), "it is in the Product Backlog");
        assert!(warns(Some(Status::Ready)));
        for status in [Status::InProgress, Status::Review, Status::Done] {
            assert!(!warns(Some(status)), "{status:?}");
        }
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
        store.send_away("m_vps", true, &[], "claude").expect("away");
        let copied = copy_item(&mut store, &Config::default(), &board, &other, "S-1");
        let (copy, refusal) = copied.expect("copy");
        assert_eq!(copy.machine, None);
        assert_away_in_seconds(refusal.expect("why"), "vps");
        let first = machine(&store, &board, "S-1");
        assert_eq!(first.as_deref(), Some("vps"), "the other one stays");
    }

    /// Nobody has asked for the Machine that the item was only started on.
    #[test]
    fn a_copy_of_an_item_that_was_started_here_has_no_machine_and_no_warning() {
        let (mut store, board, _) = demo();
        store.share_board(board.id, "b_1").expect("share");
        let other = store.get_or_create_board("other", "Other", None);
        let other = other.expect("board");
        for status in [Status::Ready, Status::InProgress] {
            store.move_item(board.id, "S-2", status).expect("move");
        }
        assert_eq!(machine(&store, &board, "S-2").as_deref(), Some("mini"));
        let excluded = toml::from_str("[machines.mini]\nassign = false\n").expect("config");
        let copied = copy_item(&mut store, &excluded, &board, &other, "S-2");
        let (copy, refusal) = copied.expect("copy");
        assert_eq!((copy.machine, refusal), (None, None));
    }

    /// Nobody has assigned it to `mini`, so that this is a new item for it.
    #[test]
    fn an_item_that_was_started_here_is_assigned_to_this_computer_as_any_other() {
        let (mut store, board, _) = demo();
        store.share_board(board.id, "b_1").expect("share");
        for status in [Status::Ready, Status::InProgress] {
            store.move_item(board.id, "S-2", status).expect("move");
        }
        let keys = ["S-2".to_string()];
        let excluded = toml::from_str("[machines.mini]\nassign = false\n").expect("config");
        let refused = assign_items(&mut store, &board, &excluded, &keys, Some("mini"));
        assert_eq!(
            refused.expect_err("excluded").to_string(),
            WHY.replace("vps", "mini")
        );

        let config = Config::default();
        assign_items(&mut store, &board, &config, &keys, Some("mini")).expect("assign");
        assign_items(&mut store, &board, &excluded, &keys, Some("mini")).expect("it has it");
        let other = store.get_or_create_board("other", "Other", None);
        let copied = copy_item(&mut store, &config, &board, &other.expect("board"), "S-2");
        assert_eq!(copied.expect("copy").0.machine.as_deref(), Some("mini"));
    }
}
