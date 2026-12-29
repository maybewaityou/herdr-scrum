//! Machines that are not there, and the work that they had (ADR 0005).
//!
//! By default nothing happens to it: an item stays where it is, however long its Machine is
//! Offline. That changes only because of what the human says, in one of two ways. They send the
//! Machine away ([`send_away`], or [`super::leaving`] over there), or its settings say after how many minutes the others go on
//! (`[machines.NAME] hand_over_after_mins`). Then this computer, the Main Machine, takes the items
//! back and puts them into the Start Queue, which chooses other Machines for them.
//!
//! What was in the settings before the human was gone must not overrule what they have said about
//! one item: the second way leaves those there that they have given to the Machine themselves.
//!
//! [`look_after`] is part of the step that every Machine does at least once a minute. Everything
//! that it does can be interrupted: what is not done is done by the next one.

use std::collections::BTreeMap;
use std::time::Duration;

use anyhow::{Context, bail};
use jiff::{SignedDuration, Timestamp};

use super::auto_review::Progress;
use super::badges::refresh_workspace_summary;
use super::dispatch::somebody_listens;
use super::notify::{as_of, notification_title, notify};
use super::start::default_agent_kind;
use super::{live_connection, machine_choice, queue, saved_progress};
use crate::config::Config;
use crate::domain::dispatch::Dispatch;
use crate::domain::facilitator::format_lasted;
use crate::domain::{Away, Board, HubLink, Item, Machine, Message, Presence};
use crate::herdr::Herdr;
use crate::store::{HandOver, NotThere, ProgressElsewhere, Store, StoreError, WentOn, WorkGoesOn};

/// When the human hears what became of the items that were handed over, although some still wait
/// for a Machine. By then nothing holds them up any more but room.
const TELL_AFTER: SignedDuration = SignedDuration::from_mins(4);

/// An item, with the slug of its board if this computer shares several.
#[derive(Debug, Clone)]
pub struct ItemThere {
    pub board: Option<String>,
    pub item: Item,
}

impl ItemThere {
    /// Its key, with the board if there are several.
    pub fn name(&self) -> String {
        name_of(self.board.as_deref(), &self.item.key)
    }
}

pub(super) fn name_of(board: Option<&str>, key: &str) -> String {
    match board {
        Some(board) => format!("{board} {key}"),
        None => key.to_string(),
    }
}

/// What sending a Machine away comes to, for the human to see before they do it.
#[derive(Debug, Clone)]
pub struct SendAway {
    pub machine: String,
    pub presence: Presence,
    /// If it is away already.
    pub away: Option<Away>,
    /// The items that are not finished there, with how far the work on each is saved here.
    pub unfinished: Vec<(ItemThere, Dispatch, ProgressElsewhere)>,
    /// Those in Review, whose commits are here, or on their way there.
    pub reported: Vec<ItemThere>,
    /// Those in the Start Queue that are assigned to it.
    pub waiting: Vec<ItemThere>,
}

impl SendAway {
    pub fn of(store: &Store, name: &str) -> anyhow::Result<Self> {
        let link = known(store, name)?;
        let machine = other(&link, name)?;
        let boards = shared(store)?;
        let slug = |board: &Board| (boards.len() > 1).then(|| board.slug.clone());
        let there = |item: Item| -> Result<ItemThere, StoreError> {
            let board = boards.iter().find(|board| board.id == item.board_id);
            Ok(ItemThere {
                board: board.and_then(slug),
                item,
            })
        };

        let mut unfinished = Vec::new();
        for (item, dispatch) in store.unfinished_at(&machine.id, None, false)? {
            let progress = store.progress_elsewhere_of(item.id)?;
            unfinished.push((there(item)?, dispatch, progress));
        }
        let mut reported = Vec::new();
        for elsewhere in store.items_elsewhere()? {
            let is_new = !{ unfinished.iter() }.any(|(it, ..)| it.item.id == elsewhere.item.id);
            if is_new && elsewhere.dispatch.machine_id == machine.id {
                reported.push(there(elsewhere.item)?);
            }
        }
        let mut waiting = Vec::new();
        for board in &boards {
            for (key, queued) in store.start_queue(board.id)? {
                if queued.machine() == Some(name)
                    && let Some(item) = store.get_item(board.id, &key)?
                {
                    waiting.push(there(item)?);
                }
            }
        }
        Ok(Self {
            machine: name.to_string(),
            presence: link.presence(name, Timestamp::now()),
            away: machine.away,
            unfinished,
            reported,
            waiting,
        })
    }

    /// The items that go on elsewhere, unless they are to be kept there: each with its status and
    /// how far it is saved here. `local` puts a time into words.
    pub fn items(&self, local: impl Fn(Timestamp) -> String) -> Vec<Message> {
        let items = self.unfinished.iter().map(|(there, dispatch, progress)| {
            let mut values = vec![there.name().into()];
            values.push(if dispatch.is_starting() {
                Message::new("no agent has started yet", []).into()
            } else {
                Message::new(there.item.status.label(), []).into()
            });
            match saved_progress::standing(progress, Some(dispatch), &local) {
                Some(saved) => {
                    values.push(saved.into());
                    Message::parts("{} · {} · {}", values)
                }
                None => Message::parts("{} · {}", values),
            }
        });
        items.collect()
    }

    /// What becomes of [`Self::items`], if there are any. With `keep`, they stay there.
    pub fn becomes(&self, keep: bool) -> Option<Message> {
        if self.unfinished.is_empty() {
            return None;
        }
        let machine = || [self.machine.clone()];
        Some(match (keep, self.presence) {
            (true, _) => Message::new("These stay on {} and are finished there:", machine()),
            (false, Presence::Online) => Message::new(
                "These go on at another machine, which the start queue chooses. {} is asked for \
                 what is not saved here yet, which takes two minutes at most:",
                machine(),
            ),
            (false, _) => Message::new(
                "These go on at another machine, which the start queue chooses, with what is \
                 saved here. Whatever else was done stays on {}:",
                machine(),
            ),
        })
    }

    /// What does not change, and what the human might not expect.
    pub fn rest(&self, keep: bool) -> Vec<Message> {
        let machine = &self.machine;
        let names = |items: &[ItemThere]| {
            let names: Vec<String> = items.iter().map(ItemThere::name).collect();
            names.join(", ")
        };
        let mut rest = Vec::new();
        if self.unfinished.is_empty() {
            let text = "No item is being worked on at {}.";
            rest.push(Message::new(text, [machine.clone()]));
        }
        if !self.reported.is_empty() {
            let text = if keep {
                "In Review, and stay there: {}."
            } else {
                "In Review, and stay there: {}. If one is returned in the meantime, another \
                 machine does the rework."
            };
            rest.push(Message::new(text, [names(&self.reported)]));
        }
        if !self.waiting.is_empty() {
            let text = "Assigned to {} in the start queue, and wait until it is back: {}.";
            rest.push(Message::new(text, [machine.clone(), names(&self.waiting)]));
        }
        let text = "{} gets no new items until it is back.";
        rest.push(Message::new(text, [machine.clone()]));
        rest
    }
}

/// What has become of a Machine that was sent away.
#[derive(Debug)]
pub struct SentAway {
    /// The names of the items that were taken from it.
    pub handed_over: Vec<String>,
    /// What has become of the work that was saved here, by the names of the items.
    pub saved: Vec<(String, Message)>,
    /// Others may have waited for room in In Progress.
    pub progress: Progress,
    /// Whether anything on this computer sees to the rest once this process is gone.
    pub is_seen_to: bool,
}

/// The connection to the Hub, if that knows a Machine called `name`.
fn known(store: &Store, name: &str) -> anyhow::Result<HubLink> {
    let link = store.hub()?.context(
        "this computer is not connected to a hub, so it knows no other machine; \
         `herdr-scrum hub connect CODE` connects it",
    )?;
    if link.machine(name).is_none() {
        let registered = link.machines.into_iter().map(|machine| machine.name);
        return Err(StoreError::MachineNotRegistered {
            name: name.to_string(),
            registered: registered.collect(),
        }
        .into());
    }
    Ok(link)
}

/// The Machine called `name`, unless it is this computer. That gives the items to the others, so
/// it cannot go away itself.
fn other<'a>(link: &'a HubLink, name: &str) -> anyhow::Result<&'a Machine> {
    if link.is_this(name) {
        bail!(
            "{name} is this computer: only another machine can be sent away from here. If it has \
             joined a board of another one, `herdr-scrum hub away` without a name says that it \
             leaves"
        );
    }
    link.machine(name)
        .context("the hub has just forgotten the machine")
}

/// The boards that this computer gives items of to other Machines.
fn shared(store: &Store) -> Result<Vec<Board>, StoreError> {
    let boards = store.shared_boards()?.into_iter();
    let boards = boards.map(|shared| store.board_by_id(shared.board_id));
    boards.filter_map(Result::transpose).collect()
}

/// Send the Machine called `name` away: it gets no new items, and what is not finished there goes
/// on elsewhere, unless that is to be kept there. That works whether or not it is online.
pub fn send_away(
    store: &mut Store,
    config: &Config,
    name: &str,
    keep: bool,
) -> anyhow::Result<SentAway> {
    let link = known(store, name)?;
    let machine = other(&link, name)?;
    let agent = default_agent_kind(config, None);
    let handed_over = store.send_away(&machine.id, keep, &agent)?;
    live_connection::wake(store);

    let boards = shared(store)?;
    let items: Vec<Item> = handed_over.into_iter().map(|handed| handed.item).collect();
    let mut sent = SentAway {
        handed_over: Vec::new(),
        saved: Vec::new(),
        progress: Progress::default(),
        is_seen_to: somebody_listens(store),
    };
    for board in &boards {
        let name = |key: &str| name_of((boards.len() > 1).then_some(&board.slug), key);
        let items = items.iter().filter(|item| item.board_id == board.id);
        let items: Vec<Item> = items.cloned().collect();
        if items.is_empty() {
            continue;
        }
        let saved = saved_progress::bring_back(store, &items);
        sent.saved
            .extend(saved.into_iter().map(|(key, note)| (name(&key), note)));
        let handed_over = items.iter().map(|item| name(&item.key));
        sent.handed_over.extend(handed_over);
        let mode = config.workspace_mode_for(&board.slug);
        refresh_workspace_summary(&Herdr::new(), store, board, mode);
        sent.progress.append(queue::go_on(store, board, config));
    }
    Ok(sent)
}

/// Have the Machine called `name` get items again. `false` if it was not away.
pub fn call_back(store: &mut Store, name: &str) -> anyhow::Result<bool> {
    let link = known(store, name)?;
    let was_away = store.is_back(&other(&link, name)?.id)?;
    live_connection::wake(store);
    Ok(was_away)
}

/// Hand over what the human wants to have handed over by `now`, and tell them what became of it.
/// Returns whether there is something new to send to the Machines, and how soon this has to be
/// done again.
pub(super) fn look_after(
    store: &mut Store,
    config: &Config,
    now: Timestamp,
) -> anyhow::Result<(bool, Option<Duration>)> {
    let mut taken = Vec::new();
    if let Some(link) = store.hub()? {
        let agent = default_agent_kind(config, None);
        for machine in &link.machines {
            for hand_over in due(store, config, &link, machine, &agent, now)? {
                taken.extend(store.hand_over(hand_over)?);
            }
        }
    }
    let items: Vec<Item> = taken.into_iter().map(|handed| handed.item).collect();
    if !items.is_empty() {
        saved_progress::bring_back(store, &items);
    }
    tell(store, config, now)?;
    let next = store.next_end_of_waiting()?.map(|end| {
        let left = end.duration_since(now);
        // A moment later, because the times are in whole seconds.
        Duration::try_from(left).unwrap_or_default() + Duration::from_secs(1)
    });
    Ok((!items.is_empty(), next))
}

/// What is to be handed over from the `machine` by `now`. It may be nothing.
fn due<'a>(
    store: &Store,
    config: &Config,
    link: &HubLink,
    machine: &'a Machine,
    agent: &'a str,
    now: Timestamp,
) -> Result<Vec<HandOver<'a>>, StoreError> {
    let all = HandOver {
        machine_id: &machine.id,
        board_id: None,
        why: NotThere::Away,
        only_chosen: false,
        agent,
    };
    let name = machine.name.as_str();
    match machine.away {
        Some(away) if away.keep => return Ok(Vec::new()),
        // Something may have got there at the same moment as the human has sent it away.
        Some(_) => return Ok(vec![all]),
        None => {}
    }
    let Some(after) = config.machine(name).hand_over_after() else {
        return Ok(Vec::new());
    };
    if link.is_this(name) || !link.has_been_absent_for(name, after, now) {
        return Ok(Vec::new());
    }
    let since = link.absent_since(name).unwrap_or(now);
    let mut due = Vec::new();
    for board in shared(store)? {
        // It would only wait, and the Machine may be the first one that can go on.
        if machine_choice::has_other(store, &board, config, link, name)? {
            due.push(HandOver {
                board_id: Some(board.id),
                why: NotThere::Offline(now.duration_since(since)),
                only_chosen: true,
                ..all
            });
        }
    }
    Ok(due)
}

/// Tell the human what became of the items that were handed over, once for each Machine that had
/// them: as soon as all have gone on, or once it is clear that some have to wait.
fn tell(store: &mut Store, config: &Config, now: Timestamp) -> anyhow::Result<()> {
    let mut machines: BTreeMap<String, Vec<WentOn>> = BTreeMap::new();
    for went_on in store.untold_hand_overs()? {
        let machine = machines.entry(went_on.from.clone()).or_default();
        machine.push(went_on);
    }
    for (machine, items) in machines {
        let is_clear = |it: &WentOn| !it.is_queued || now.duration_since(it.at) >= TELL_AFTER;
        if !items.iter().all(is_clear) || !store.claim_hand_overs(&items)? {
            continue;
        }
        if !config.notifications.enabled {
            continue;
        }
        let first = items.first().map(|it| it.board.as_str());
        let board = first.filter(|first| items.iter().all(|it| it.board == *first));
        let title = notification_title(board);
        let body = text(
            &machine,
            &items,
            board.is_none(),
            &staying(store, &machine)?,
        );
        if let Err(error) = notify(&config.notifications, &title, &body) {
            store.release_hand_overs(&items)?;
            bail!("the notification about a hand-over could not be sent: {error}");
        }
    }
    Ok(())
}

/// The keys of the items that stay at a Machine although it is Offline, because the human has
/// given them to it.
fn staying(store: &Store, machine: &str) -> Result<Vec<String>, StoreError> {
    let link = store.hub()?;
    let there = link.as_ref().and_then(|link| link.machine(machine));
    let Some(there) = there.filter(|there| there.away.is_none() && !there.online) else {
        return Ok(Vec::new());
    };
    let unfinished = store.unfinished_at(&there.id, None, false)?.into_iter();
    Ok(unfinished.map(|(item, _)| item.key).collect())
}

fn text(machine: &str, items: &[WentOn], with_board: bool, staying: &[String]) -> String {
    let items = items.iter().map(|it| {
        let name = name_of(with_board.then_some(&it.board), &it.key);
        let place = match &it.to {
            Some(to) if it.is_not_started => format!("did not start on {to}"),
            Some(to) => format!("to {to}"),
            None if it.is_queued => "waits for a machine".to_string(),
            None => "is not queued any more".to_string(),
        };
        let with = match it.with {
            WorkGoesOn::From {
                at,
                left_out: false,
            } => format!("work as of {}", as_of(at)),
            WorkGoesOn::From { at, left_out: true } => format!(
                "committed work as of {}; what was not committed was too large to send and is \
                 only on {machine}",
                as_of(at)
            ),
            WorkGoesOn::Unsaved => "nothing was saved, so it is begun anew".to_string(),
            WorkGoesOn::Unstarted => "no agent had started".to_string(),
        };
        format!("{name} {place} ({with})")
    });
    let items: Vec<String> = items.collect();
    let mut text = format!("handed over from {machine}: {}", items.join(", "));
    if !staying.is_empty() {
        let keys = staying.join(", ");
        text += &format!("; {keys} stays there, because you have chosen that machine");
    }
    text
}

/// What becomes of the work at a Machine that is Offline for so long that the human hears of it.
/// `None` if there is none, if no other one could go on with it, or if the human has already said
/// what is to become of it.
pub(super) fn what_goes_on(
    store: &Store,
    board: &Board,
    config: &Config,
    link: &HubLink,
    name: &str,
) -> Result<Option<String>, StoreError> {
    let Some(machine) = link.machine(name).filter(|there| there.away.is_none()) else {
        return Ok(None);
    };
    let keys = |only_chosen| -> Result<Vec<String>, StoreError> {
        let there = store.unfinished_at(&machine.id, Some(board.id), only_chosen)?;
        Ok(there.into_iter().map(|(item, _)| item.key).collect())
    };
    let all = keys(false)?;
    if all.is_empty() || !machine_choice::has_other(store, board, config, link, name)? {
        return Ok(None);
    }
    let away = format!("`herdr-scrum hub away {name}`");
    let Some(after) = config.machine(name).hand_over_after() else {
        return Ok(Some(format!("{away} has other machines go on with it")));
    };
    let chosen = keys(true)?;
    let given: Vec<String> = { all.iter() }
        .filter(|key| !chosen.contains(key))
        .cloned()
        .collect();
    let mut texts = Vec::new();
    if !chosen.is_empty() {
        texts.push(format!(
            "another machine goes on with {} once that has lasted {}",
            chosen.join(", "),
            format_lasted(after)
        ));
    }
    if !given.is_empty() {
        texts.push(format!(
            "{} stays there, because you have chosen that machine; {away} hands it over",
            given.join(", ")
        ));
    }
    Ok(Some(texts.join("; ")))
}

/// Whether the Rework of an item in Review goes to another Machine than `machine`, which has it:
/// the human has sent that away, and does not want it to finish what it has.
pub(super) fn is_done_elsewhere(store: &Store, machine: &str) -> Result<bool, StoreError> {
    let away = store.hub()?.and_then(|link| link.away(machine));
    Ok(away.is_some_and(|away| !away.keep))
}

#[cfg(test)]
pub mod tests {
    use super::*;

    impl SendAway {
        /// `item` is worked on at `machine`, which has one more in Review.
        pub fn sample(machine: &str, item: Item, dispatch: Dispatch) -> Self {
            let there = |item: Item| ItemThere { board: None, item };
            Self {
                machine: machine.to_string(),
                presence: Presence::Online,
                away: None,
                reported: vec![there(item.clone())],
                waiting: vec![there(item.clone())],
                unfinished: vec![(there(item), dispatch, ProgressElsewhere::default())],
            }
        }
    }

    use std::fs;

    use crate::store::dispatched_to_mini;
    use crate::test_script::write_script;

    /// The Main Machine `mac`, whose notifications end up in a file, with S-1 at `mini`.
    fn mac() -> (tempfile::TempDir, Store, Board, Config) {
        let temp = tempfile::tempdir().expect("a directory");
        let mut store = Store::open_in_memory().expect("store");
        let board = store.get_or_create_board("demo", "Demo", None);
        let board = board.expect("board");
        dispatched_to_mini(&mut store, &board);
        let told = temp.path().join("told");
        let notify = temp.path().join("notify");
        let script = format!("#!/bin/sh\necho \"$1|$2\" >> '{}'\n", told.display());
        write_script(&notify, &script);
        let mut config = Config::default();
        config.notifications.enabled = true;
        config.notifications.command = Some(notify.display().to_string());
        (temp, store, board, config)
    }

    /// This computer gets no items, so all have to wait.
    fn not_here(config: &mut Config) {
        let excluded: Config = toml::from_str("[machines.mac]\nassign = false\n").expect("config");
        config.machines = excluded.machines;
    }

    fn told(temp: &tempfile::TempDir) -> Vec<String> {
        let told = fs::read_to_string(temp.path().join("told")).unwrap_or_default();
        told.lines().map(str::to_string).collect()
    }

    #[test]
    fn the_human_hears_once_what_became_of_the_items_or_what_they_wait_for() {
        let (temp, mut store, _, mut config) = mac();
        not_here(&mut config);
        let sent = send_away(&mut store, &config, "mini", false).expect("away");
        assert_eq!(sent.handed_over, ["S-1"]);
        let now = Timestamp::now();
        // It may still go on in a moment.
        look_after(&mut store, &config, now).expect("the step");
        look_after(&mut store, &config, now + SignedDuration::from_mins(3)).expect("the step");
        assert_eq!(told(&temp), [""; 0]);
        for minutes in [5, 6] {
            let later = now + SignedDuration::from_mins(minutes);
            look_after(&mut store, &config, later).expect("the step");
        }
        let expected = "herdr-scrum · demo|handed over from mini: S-1 waits for a machine (nothing \
                        was saved, so it is begun anew)";
        assert_eq!(told(&temp), [expected]);
    }

    #[test]
    fn one_notification_that_cannot_be_sent_is_sent_later() {
        let (temp, mut store, _, mut config) = mac();
        not_here(&mut config);
        send_away(&mut store, &config, "mini", false).expect("away");
        let mut broken = config.clone();
        broken.notifications.command = Some("/nonexistent/notify".to_string());
        let later = Timestamp::now() + SignedDuration::from_mins(5);
        let failed = look_after(&mut store, &broken, later).expect_err("nobody heard it");
        assert!(failed.to_string().contains("could not be sent"), "{failed}");
        look_after(&mut store, &config, later).expect("the step");
        assert_eq!(told(&temp).len(), 1);
    }

    #[test]
    fn the_notification_says_where_each_item_went_and_with_what() {
        let at: Timestamp = "2026-12-29T09:30:00Z".parse().expect("a time");
        let went = |key: &str, to: Option<&str>, with| WentOn {
            turn: 1,
            item_id: 1,
            board_id: 1,
            board: "demo".to_string(),
            key: key.to_string(),
            from: "mini".to_string(),
            at,
            is_queued: to.is_none(),
            to: to.map(str::to_string),
            is_not_started: false,
            with,
        };
        let from = |left_out| WorkGoesOn::From { at, left_out };
        let failed = WentOn {
            is_not_started: true,
            ..went("S-4", Some("air"), from(false))
        };
        let items = [
            went("S-1", Some("air"), from(false)),
            went("S-2", Some("mac"), from(true)),
            went("S-3", None, WorkGoesOn::Unstarted),
            failed,
        ];
        let clock = as_of(at);
        assert_eq!(
            text("mini", &items, false, &["S-9".to_string()]),
            format!(
                "handed over from mini: S-1 to air (work as of {clock}), S-2 to mac (committed work \
                 as of {clock}; what was not committed was too large to send and is only on mini), \
                 S-3 waits for a machine (no agent had started), S-4 did not start on air (work as \
                 of {clock}); S-9 stays there, because you have chosen that machine"
            )
        );
        assert!(text("mini", &items[..1], true, &[]).contains("demo S-1 to air"));
    }

    #[test]
    fn the_notice_about_a_machine_that_is_offline_says_what_the_human_can_do() {
        let (_temp, mut store, board, config) = mac();
        let set = |text: &str| -> Config { toml::from_str(text).expect("config") };
        let next = |store: &Store, config: &Config| {
            let link = store.hub().expect("read").expect("a connection");
            what_goes_on(store, &board, config, &link, "mini").expect("no error")
        };
        let by_hand = "`herdr-scrum hub away mini` has other machines go on with it";
        assert_eq!(next(&store, &config).as_deref(), Some(by_hand));
        let given = "S-1 stays there, because you have chosen that machine; `herdr-scrum hub away \
                     mini` hands it over";
        let after = set("[machines.mini]\nhand_over_after_mins = 45\n");
        assert_eq!(next(&store, &after).as_deref(), Some(given));
        // Nobody else gets items.
        assert_eq!(next(&store, &set("[machines.mac]\nassign = false\n")), None);
        // The human knows that it is not there.
        let link = store.hub().expect("read").expect("a connection");
        let id = link.machine("mini").expect("mini").id.clone();
        store.send_away(&id, true, "claude").expect("away");
        assert_eq!(next(&store, &config), None);
    }

    #[test]
    fn a_name_that_leads_nowhere_changes_nothing() {
        let (_temp, mut store, _, config) = mac();
        let refused = |result: anyhow::Result<SentAway>| result.expect_err("refused").to_string();
        let why = refused(send_away(&mut store, &config, "mimi", false));
        assert!(why.contains("mimi"), "{why}");
        let why = refused(send_away(&mut store, &config, "mac", false));
        assert!(why.starts_with("mac is this computer"), "{why}");
        let mut alone = Store::open_in_memory().expect("store");
        let why = call_back(&mut alone, "mini")
            .expect_err("refused")
            .to_string();
        assert!(
            why.starts_with("this computer is not connected to a hub"),
            "{why}"
        );
    }
}
