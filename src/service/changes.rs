//! What other Machines ask of this computer, the Main Machine of a board: that it changes an item.
//!
//! Every step calls [`begin`], which has a process of its own carry the requests out with [`make`].
//! It does what the board and the commands do here, with the functions that they call, so the same
//! rules apply. Nothing that a human can only do on this computer has a way in, such as `--force`
//! (ADR 0008).
//!
//! Each request is done once at most: whoever does it has taken it out of the database before. What
//! is known at once is the answer. Checks, merges and new agents can take minutes, so the answer
//! says that they have begun, and the next request does not wait for them.

use std::sync::mpsc::{self, Sender};
use std::thread;
use std::time::Duration;

use anyhow::Context;
use serde_json::{Map, Value, json};

use super::archive::{ArchiveAction, ArchiveResult, archive_items};
use super::assign::{guard_new_item, update_item_since};
use super::auto_review::{self, tab::Alive};
use super::live_connection;
use super::moves::{MoveOptions, MoveOutcome, block_item, move_one_telling, unblock_item};
use super::queue;
use super::refusal::Refusal;
use super::release::LeftOpen;
use super::rework::rework_item_telling;
use super::shared_boards::look_who_has_joined;
use super::start::StartOptions;
use crate::config::Config;
use crate::domain::{
    Board, ChangeAction, ChangeAnswer, ChangeProblem, ChangeRequest, Changed, EventKind, Item,
    ItemEdit, ItemKind, Message, NewItem, NextStep, NotChanged, Place, ReworkBy, ReworkKind,
    Sprint, Status, Unfit, edited_meanwhile,
};
use crate::herdr::Herdr;
use crate::store::{NewRework, ReorderTarget, Store, StoreError};

/// The lock of the process that carries the requests out.
const LOCK: &str = "changes";

/// What is different from a move on this computer: nobody can start an agent from another Machine.
const UNREVIEWED: &str = "Automatic Review does not begin if the item was moved from another \
                          machine; start the review on the main machine";

/// How a request moves an item. What it can change of that is up to the protocol.
const MOVE: MoveOptions = MoveOptions {
    force: false,
    undo: false,
    skip_herdr: false,
    accepting: None,
    unreviewed: true,
    say_ahead: None,
};

/// How long the next request waits for one that is neither done nor has begun what takes long. It
/// is valid for half a minute.
const IN_TURN: Duration = Duration::from_secs(5);

/// Have another process carry out the requests that have arrived. What cannot be read now can be
/// at the next step, if it is not too late then.
pub(super) fn begin(store: &mut Store, config: &Config) {
    let requests = store.change_requests().unwrap_or_default();
    if requests.is_empty() || Alive::is_held(store, LOCK) {
        return;
    }
    if let Err(error) = start(store, config) {
        let why = NotChanged::new(ChangeProblem::Failed, format!("{error:#}"));
        for request in requests {
            let _ = settle(
                store,
                &request,
                Some(&ChangeAnswer::NotChanged(why.clone())),
            );
        }
    }
}

/// Have another process call [`make`]. It goes on when this one ends, as the Background Timer does
/// after each step.
#[cfg(not(test))]
fn start(_store: &mut Store, _config: &Config) -> anyhow::Result<()> {
    Ok(crate::process::begin_apart(&["hub", "make-changes"])?)
}

/// The test binary would run all tests once more.
#[cfg(test)]
fn start(store: &mut Store, config: &Config) -> anyhow::Result<()> {
    make(store, &|| config.clone())
}

/// Carry out what others have asked for, in the order in which it came. If another process does
/// that already, this one has nothing to do. `settings` reads them anew for each request: the human
/// may just have taken a permission back.
pub fn make(store: &mut Store, settings: &dyn Fn() -> Config) -> anyhow::Result<()> {
    // It ends when all threads have: this process does not before that, whatever goes wrong.
    thread::scope(|threads| {
        loop {
            let alive =
                Alive::hold_in_turn(store, LOCK).context("lock the requests for changes")?;
            let Some(alive) = alive else {
                return Ok(());
            };
            while let Some(request) = store.change_requests()?.into_iter().next() {
                if let Some(change) = look_into(store, settings(), &request)? {
                    let (answered, is_answered) = mpsc::channel();
                    let answers = Answers::new(store, &change, answered)?;
                    let own = another(store)?;
                    if store.in_one_transaction(|it| it.take_change_request(&request))? {
                        #[cfg(test)]
                        let herdr = crate::config::TEST_HERDR_BIN.with_borrow(Clone::clone);
                        threads.spawn(move || {
                            #[cfg(test)]
                            crate::config::TEST_HERDR_BIN.set(herdr);
                            change.carry_out(own, answers);
                        });
                        // It also goes on when the thread has ended without an answer.
                        let _ = is_answered.recv_timeout(IN_TURN);
                    }
                }
                live_connection::wake(store);
            }
            drop(alive);
            // Whoever has recorded another one since then has left it to this process.
            if store.change_requests()?.is_empty() {
                return Ok(());
            }
        }
    })
}

/// The same database once more, for another thread.
fn another(store: &Store) -> anyhow::Result<Store> {
    let path = store.path().context("the database is not in a file")?;
    Ok(Store::open(path)?)
}

/// Be done with a request for which nothing is to be done. Without an answer if it came too late.
fn settle(
    store: &mut Store,
    request: &ChangeRequest,
    answer: Option<&ChangeAnswer>,
) -> Result<(), StoreError> {
    store.in_one_transaction(|handling| {
        if handling.take_change_request(request)?
            && let Some(answer) = answer
        {
            handling.answer_change_request(request, answer)?;
        }
        Ok(())
    })
}

/// A request that may be carried out now.
struct Change {
    request: ChangeRequest,
    config: Config,
    board: Board,
    /// The one that is to be changed, as it is now. `None` for one that is to be created.
    item: Option<Item>,
    /// What is left to be done. An edit has no field any more that is as wanted already.
    action: ChangeAction,
}

/// Look at a request in the order that the protocol gives. If nothing is to be done for it, this
/// says so to the Machine that asks, and there is nothing left.
fn look_into(
    store: &mut Store,
    config: Config,
    request: &ChangeRequest,
) -> Result<Option<Change>, StoreError> {
    let (true, Some(hub)) = (request.is_valid(store.hub_time()?), store.hub()?) else {
        settle(store, request, None)?;
        return Ok(None);
    };
    let me = hub.name;
    let not_changed = |code, why: String| ChangeAnswer::NotChanged(NotChanged::new(code, why));

    let mut shared = store.shared_boards()?.into_iter();
    let shared = shared.rfind(|shared| shared.hub_id == request.board);
    let board = match shared {
        Some(shared) => store.board_by_id(shared.board_id)?,
        None => None,
    };
    let Some(board) = board else {
        let why = format!("this board is not on {me} any more");
        settle(
            store,
            request,
            Some(&not_changed(ChangeProblem::NoBoard, why)),
        )?;
        return Ok(None);
    };
    let machine = &request.payload.machine;
    let is_known = is_from_who_it_says(store, request)?;
    if is_known && config.settings_unreadable {
        let why = format!("{me} cannot read its settings at the moment");
        settle(
            store,
            request,
            Some(&not_changed(ChangeProblem::Failed, why)),
        )?;
        return Ok(None);
    }
    if !is_known || !config.machine(machine).may_change {
        let why = format!("{me} does not let {machine} change this board");
        settle(
            store,
            request,
            Some(&not_changed(ChangeProblem::NotAllowed, why)),
        )?;
        return Ok(None);
    }
    let action = match request.payload.action() {
        Ok(action) => action,
        Err(unfit) => {
            let answer = match unfit {
                Unfit::Unknown(what) => {
                    let version = env!("CARGO_PKG_VERSION");
                    let why = format!("herdr-scrum {version} on {me} does not know {what}");
                    not_changed(ChangeProblem::NotSupported, why)
                }
                Unfit::Wrong(why) => not_changed(ChangeProblem::Refused, why),
            };
            settle(store, request, Some(&answer))?;
            return Ok(None);
        }
    };
    match what_is_left(store, &board, request.payload.key.as_deref(), action)? {
        Ok((item, action)) => Ok(Some(Change {
            request: request.clone(),
            config,
            board,
            item,
            action,
        })),
        Err(answer) => {
            settle(store, request, Some(&answer))?;
            Ok(None)
        }
    }
}

/// Whether the Machine that has sent a request has joined its board and has the name that is signed.
/// The name of the sender comes from the Hub: whoever controls that could give the one of a Machine
/// that is allowed to another.
fn is_from_who_it_says(store: &mut Store, request: &ChangeRequest) -> Result<bool, StoreError> {
    let has_joined = |store: &Store| store.has_joined_by_id(&request.board, &request.from);
    if has_joined(store)? != Some(true) {
        // Without the Hub, nobody would hear of this either.
        let _ = look_who_has_joined(store);
    }
    let name = store.machine_name(&request.from)?;
    Ok(has_joined(store)? == Some(true) && name.as_ref() == Some(&request.payload.machine))
}

/// An item and what is to be done with it, or the answer if that is nothing.
type Left = Result<(Option<Item>, ChangeAction), ChangeAnswer>;

/// Compare what the human has seen with the board as it is now.
fn what_is_left(
    store: &Store,
    board: &Board,
    key: Option<&str>,
    action: ChangeAction,
) -> Result<Left, StoreError> {
    let sprint = store.current_sprint(board.id)?;
    let mut now = Map::new();
    let mut why = None;
    if let Some(wanted) = action.sprint()
        && sprint.as_ref().is_none_or(|sprint| sprint.name != wanted)
    {
        let name = sprint.as_ref().map(|sprint| &sprint.name);
        now.insert("sprint".to_string(), json!(name));
        why = Some(format!("{wanted} is not the active sprint any more"));
    }
    let Some(key) = key else {
        return Ok(match why {
            Some(why) => Err(ChangeAnswer::NotChanged(NotChanged::stale(why, now))),
            None => Ok((None, action)),
        });
    };

    let mut items = Vec::new();
    for key in [Some(key), action.other_item()].into_iter().flatten() {
        let Some(item) = store.get_item(board.id, key)? else {
            let why = StoreError::ItemNotFound(key.to_string()).to_string();
            let why = NotChanged::new(ChangeProblem::NoItem, why);
            return Ok(Err(ChangeAnswer::NotChanged(why)));
        };
        items.push(item);
    }
    let item = items.remove(0);
    let is_about_archive = matches!(
        action,
        ChangeAction::Archive { .. } | ChangeAction::Unarchive { .. }
    );
    if item.archived_at.is_some() && !is_about_archive {
        now.insert("archived".to_string(), json!(true));
        why = Some(format!("{key} is archived now"));
    }
    if now.is_empty() && is_as_wanted(store, &item, &action, sprint.as_ref())? {
        return Ok(Err(ChangeAnswer::Changed(Changed {
            key: item.key,
            status: item.status,
            next: None,
            notes: Vec::new(),
        })));
    }

    let (differs, reason) = differences(store, &item, &action)?;
    now.extend(differs);
    if !now.is_empty() {
        let why = NotChanged::stale(why.unwrap_or(reason), now);
        return Ok(Err(ChangeAnswer::NotChanged(why)));
    }
    let action = match action {
        ChangeAction::Edit { edit, seen } => ChangeAction::Edit {
            edit: Box::new(edit.without(&ItemEdit::of(&item).trimmed())),
            seen,
        },
        action => action,
    };
    Ok(Ok((Some(item), action)))
}

/// Whether nothing has to be written. What a human decides once more, or what has a reason or a
/// place, is another matter.
fn is_as_wanted(
    store: &Store,
    item: &Item,
    action: &ChangeAction,
    sprint: Option<&Sprint>,
) -> Result<bool, StoreError> {
    let is_in_sprint = item.sprint_id.is_some() && item.sprint_id == sprint.map(|it| it.id);
    let waits_for = |on: &str| -> Result<bool, StoreError> {
        let (blockers, _) = store.dependencies_for_item(item.board_id, &item.key)?;
        Ok(blockers.iter().any(|blocker| blocker.key == on))
    };
    Ok(match action {
        ChangeAction::Move { to, .. } => item.status == *to,
        ChangeAction::AddToSprint { .. } => is_in_sprint,
        ChangeAction::RemoveFromSprint { .. } => !is_in_sprint,
        ChangeAction::Archive { .. } => item.archived_at.is_some(),
        ChangeAction::Unarchive { .. } => item.archived_at.is_none(),
        ChangeAction::AddDependency { on, .. } => waits_for(on)?,
        ChangeAction::RemoveDependency { on, .. } => !waits_for(on)?,
        ChangeAction::Edit { edit, .. } => {
            let now = ItemEdit::of(item).trimmed();
            edit.clone().without(&now).fields().is_empty()
        }
        ChangeAction::Accept(_)
        | ChangeAction::Rework { .. }
        | ChangeAction::Block { .. }
        | ChangeAction::Unblock { .. }
        | ChangeAction::Rank { .. }
        | ChangeAction::Create { .. } => false,
    })
}

/// What of an item is not as the human has seen it, and a sentence about that.
fn differences(
    store: &Store,
    item: &Item,
    action: &ChangeAction,
) -> Result<(Map<String, Value>, String), StoreError> {
    let key = &item.key;
    let is_now = format!("{key} is {} now", item.status.label());
    if let ChangeAction::Edit { edit, seen } = action {
        let now = edited_meanwhile(item, edit, seen);
        // In the order in which the history names them.
        let fields = edit.fields().into_iter();
        let fields: Vec<_> = fields.filter(|field| now.contains_key(*field)).collect();
        let why = StoreError::ChangedMeanwhile(fields.join(", ")).to_string();
        return Ok((now, why));
    }
    if let ChangeAction::Accept(seen) | ChangeAction::Rework { seen, .. } = action {
        let report = store.seen_report(item)?;
        let now = seen.stale(&report);
        let why = match (&report.reported_at, &report.since) {
            _ if now.contains_key("status") => is_now,
            (Some(at), _) if now.contains_key("reported_at") => {
                format!("{key} was reported again at {at}")
            }
            (None, _) if now.contains_key("reported_at") => {
                format!("{key} has no Completion Report any more")
            }
            (_, Some(at)) => format!("{key} came to Review again at {at}"),
            _ => is_now,
        };
        return Ok((now, why));
    }
    let mut now = Map::new();
    if action.seen_status().is_some_and(|seen| seen != item.status) {
        now.insert("status".to_string(), json!(item.status));
    }
    Ok((now, is_now))
}

/// Tells the Machine that asks what has become of its request, once.
struct Answers {
    /// Another one than that of the change, which is in use when it says that something has begun.
    store: Store,
    request: ChangeRequest,
    board_id: i64,
    /// Whoever waits for the answer. `None` once it was given.
    waiting: Option<Sender<()>>,
}

impl Answers {
    fn new(store: &Store, change: &Change, waiting: Sender<()>) -> anyhow::Result<Self> {
        Ok(Self {
            store: another(store)?,
            request: change.request.clone(),
            board_id: change.board.id,
            waiting: Some(waiting),
        })
    }

    fn is_given(&self) -> bool {
        self.waiting.is_none()
    }

    /// If it cannot be written, the other Machine says that it does not know what has happened.
    fn give(&mut self, answer: &ChangeAnswer) {
        let Some(waiting) = self.waiting.take() else {
            return;
        };
        let request = &self.request;
        let written = self
            .store
            .in_one_transaction(|handling| handling.answer_change_request(request, answer));
        if written.is_ok() {
            live_connection::wake(&self.store);
        }
        drop(waiting);
    }

    fn changed(&mut self, done: Done) {
        if let Ok(Some(item)) = self.store.get_item(self.board_id, &done.key) {
            self.give(&ChangeAnswer::Changed(Changed {
                key: item.key,
                status: item.status,
                next: done.next,
                notes: done.notes,
            }));
        }
        // Whoever waits hears that there will be no answer.
        self.waiting = None;
    }

    /// Nothing that is known speaks against it, and `next` takes its time.
    fn has_begun(&mut self, next: NextStep) {
        if let Some(key) = self
            .request
            .payload
            .key
            .clone()
            .filter(|_| !self.is_given())
        {
            let next = Some(next);
            let notes = Vec::new();
            self.changed(Done { key, next, notes });
        }
    }
}

/// What was done, as far as the store does not say it.
struct Done {
    key: String,
    next: Option<NextStep>,
    notes: Vec<String>,
}

impl Change {
    fn carry_out(self, mut store: Store, mut answers: Answers) {
        let item = self.item.as_ref().map(|item| item.id);
        let machine = &self.request.payload.machine;
        let (kinds, most) = self.recorded();
        let done = store
            .act_for(machine, item, kinds, most)
            .map_err(anyhow::Error::from)
            .and_then(|()| self.act(&mut store, &mut answers));
        match done {
            Ok(done) => answers.changed(done),
            Err(error) if answers.is_given() => self.has_failed(&mut store, &error),
            // It was done, and something after that went wrong.
            Err(_) if store.has_acted().unwrap_or(true) => {}
            // An answer would say that the board is as before, but a Reviewer that had given up was
            // cancelled, for example.
            Err(error) if store.has_changed_a_board().unwrap_or(true) => {
                self.has_failed(&mut store, &error);
            }
            Err(error) => answers.give(&self.why_not(&store, &error)),
        }
        // The next request need not wait for what follows.
        drop(answers);
        if self.makes_room() {
            // What comes of that is for the human here, who sees it on the board.
            queue::go_on(&mut store, &self.board, &self.config);
        }
    }

    /// The entries of the history that say that it was done, and how many there are at most. They
    /// have the name of the Machine that asks. What follows from it is this computer's doing.
    fn recorded(&self) -> (&'static [EventKind], u32) {
        let kinds: &[EventKind] = match self.action {
            // The first of these. An item that waits to be merged is accepted already.
            ChangeAction::Accept(_) => {
                const ACCEPTED: &[EventKind] = &[
                    EventKind::FinalizeQueued,
                    EventKind::FinalizeRequested,
                    EventKind::Moved,
                ];
                return (ACCEPTED, 1);
            }
            ChangeAction::Rework { .. } => &[EventKind::ReworkRequested],
            ChangeAction::Move { .. } => &[EventKind::Moved],
            ChangeAction::Block { .. } => &[EventKind::Blocked],
            ChangeAction::Unblock { .. } => &[EventKind::Unblocked],
            // It leaves the one that it is in.
            ChangeAction::AddToSprint { .. } => {
                &[EventKind::RemovedFromSprint, EventKind::AddedToSprint]
            }
            ChangeAction::RemoveFromSprint { .. } => &[EventKind::RemovedFromSprint],
            ChangeAction::Rank { .. } => &[EventKind::Ranked],
            ChangeAction::Archive { .. } => &[EventKind::Archived],
            ChangeAction::Unarchive { .. } => &[EventKind::Unarchived],
            ChangeAction::Edit { .. } => &[EventKind::Edited, EventKind::MachineChanged],
            ChangeAction::Create { .. } => &[EventKind::Created, EventKind::AddedToSprint],
            ChangeAction::AddDependency { .. } => &[EventKind::DependencyAdded],
            ChangeAction::RemoveDependency { .. } => &[EventKind::DependencyRemoved],
        };
        (kinds, u32::try_from(kinds.len()).unwrap_or(u32::MAX))
    }

    /// Whether others in a queue may have waited for this. The other functions see to that
    /// themselves.
    fn makes_room(&self) -> bool {
        matches!(
            self.action,
            ChangeAction::Block { .. }
                | ChangeAction::Archive { .. }
                | ChangeAction::RemoveDependency { .. }
        )
    }

    /// Do what the board and the commands do here for the same.
    fn act(&self, store: &mut Store, answers: &mut Answers) -> anyhow::Result<Done> {
        let (board, config) = (&self.board, &self.config);
        let Some(item) = &self.item else {
            return self.create(store);
        };
        let key = item.key.as_str();
        let mut notes = Vec::new();
        match &self.action {
            ChangeAction::Accept(_) => {
                let mut begun = |next| answers.has_begun(next);
                let begun = Some(&mut begun as _);
                let to = Status::Done;
                let outcome = move_one_telling(store, board, config, key, to, MOVE, begun)?;
                notes = notes_of(&outcome);
            }
            ChangeAction::Rework { reason, .. } => {
                let mut begun = |next| answers.has_begun(next);
                let options = StartOptions::from_config(config, board, None)?;
                let rework = NewRework {
                    by: ReworkBy::Human,
                    kind: Some(ReworkKind::Human),
                    agent_kind: None,
                    reason,
                    commit: None,
                    unmerged_base: None,
                };
                let outcome = rework_item_telling(
                    store,
                    board,
                    config,
                    key,
                    rework,
                    &options,
                    &mut |_| {},
                    Some(&mut begun),
                )?;
                // An agent here gets the reason after the answer. If this comes first, the item is
                // on its way to another Machine or waits for one, and has left Review.
                notes = outcome.warnings.iter().map(Message::to_string).collect();
            }
            ChangeAction::Move { to, .. } => {
                let outcome = move_one_telling(store, board, config, key, *to, MOVE, None)?;
                notes = notes_of(&outcome);
                if *to == Status::Review && auto_review::is_on(config, board) {
                    notes.push(UNREVIEWED.to_string());
                }
            }
            ChangeAction::Block { reason, .. } => {
                block_item(store, board, config, key, reason.as_deref(), None)?;
            }
            ChangeAction::Unblock { reason, .. } => {
                let reason = reason.as_deref();
                let outcome = unblock_item(store, board, config, key, reason, None)?;
                notes = notes_of(&outcome);
            }
            ChangeAction::AddToSprint { .. } => {
                let sprint = store.current_sprint(board.id)?;
                let sprint = sprint.ok_or(StoreError::NoActiveSprint(board.id))?;
                store.set_item_sprint(board.id, key, Some(sprint.id))?;
            }
            ChangeAction::RemoveFromSprint { .. } => {
                store.set_item_sprint(board.id, key, None)?;
            }
            ChangeAction::Rank { place, .. } => {
                let target = match place {
                    Place::Before(other) => ReorderTarget::Before(other.clone()),
                    Place::After(other) => ReorderTarget::After(other.clone()),
                };
                store.reorder_item(board.id, key, target)?;
            }
            ChangeAction::Archive { .. } => {
                notes = self.archive(store, item, ArchiveAction::Archive)?;
            }
            ChangeAction::Unarchive { .. } => {
                notes = self.archive(store, item, ArchiveAction::Restore)?;
            }
            ChangeAction::Edit { edit, .. } => {
                let edited = update_item_since(store, config, item, edit, None)?;
                notes = edited.warning.iter().map(Message::to_string).collect();
            }
            ChangeAction::AddDependency { on, .. } => store.add_dependency(board.id, key, on)?,
            ChangeAction::RemoveDependency { on, .. } => {
                store.remove_dependency(board.id, key, on)?;
            }
            ChangeAction::Create { .. } => return self.create(store),
        }
        let key = key.to_string();
        let notes = notes.iter().map(|note| one_line(note)).collect();
        Ok(Done {
            key,
            // Whatever goes on after the answer has said so when it began.
            next: None,
            notes,
        })
    }

    /// What is not said is as in `item new`.
    fn create(&self, store: &mut Store) -> anyhow::Result<Done> {
        let ChangeAction::Create { sprint, new } = &self.action else {
            anyhow::bail!("there is no item to change");
        };
        let fields = new.as_ref().clone();
        let new = NewItem {
            kind: fields.kind.unwrap_or(ItemKind::Task),
            title: fields.title.unwrap_or_default(),
            description: fields.description.flatten(),
            acceptance: fields.acceptance.flatten(),
            priority: fields.priority.unwrap_or(3),
            points: fields.points.flatten(),
            difficulty: fields.difficulty.flatten(),
            labels: fields.labels.unwrap_or_default(),
            external_ref: fields.external_ref.flatten(),
            workspace_id: None,
            pane_id: None,
            tab_id: None,
            agent_name: None,
            due_on: fields.due_on.flatten(),
            estimate_minutes: fields.estimate_minutes.flatten(),
            spent_minutes: fields.spent_minutes.flatten(),
            goal_item: false,
            machine: fields.machine.flatten(),
        };
        guard_new_item(store, &self.config, &new)?;
        let sprint = match sprint {
            Some(_) => {
                let sprint = store.current_sprint(self.board.id)?;
                Some(sprint.ok_or(StoreError::NoActiveSprint(self.board.id))?.id)
            }
            None => None,
        };
        Ok(Done {
            key: store.create_item(self.board.id, &new, sprint)?.key,
            next: None,
            notes: Vec::new(),
        })
    }

    fn archive(
        &self,
        store: &mut Store,
        item: &Item,
        action: ArchiveAction,
    ) -> anyhow::Result<Vec<String>> {
        let keys = [item.key.clone()];
        let herdr = Herdr::new();
        let outcome = archive_items(&herdr, store, &self.board, &keys, action, &self.config);
        let mut notes = Vec::new();
        for result in outcome.results {
            match result {
                ArchiveResult::Archived { item, unlink_error } => {
                    if item.status.is_in_flight() {
                        notes.push(format!(
                            "{} was {}; archiving removes it from sprint stats",
                            item.key,
                            item.status.label()
                        ));
                    }
                    notes.extend(unlink_error.map(|error| {
                        let key = &item.key;
                        format!("{key} archived, but clearing its link failed: {error}")
                    }));
                }
                ArchiveResult::Restored {
                    item,
                    from_closed_sprint: true,
                } => notes.push(format!(
                    "the sprint of {} is closed, so it returned to the Backlog",
                    item.key
                )),
                ArchiveResult::Restored { .. } => {}
                ArchiveResult::Failed { error, .. } => return Err(error.into()),
            }
        }
        notes.extend(still_open(&outcome.left_open));
        Ok(notes)
    }

    /// Why nothing was done. Somebody else may have changed the item in this moment: then that is
    /// the reason, or it is as wanted by now.
    fn why_not(&self, store: &Store, error: &anyhow::Error) -> ChangeAnswer {
        let key = self.request.payload.key.as_deref();
        let action = self.request.payload.action();
        let left = action.map(|action| what_is_left(store, &self.board, key, action));
        if let Ok(Ok(Err(answer))) = left {
            return answer;
        }
        let code = match error.downcast_ref::<StoreError>() {
            Some(StoreError::ItemNotFound(_)) => ChangeProblem::NoItem,
            Some(StoreError::Sqlite(_) | StoreError::Io(_) | StoreError::Json(_)) => {
                ChangeProblem::Failed
            }
            Some(_) => ChangeProblem::Refused,
            None if error.downcast_ref::<Refusal>().is_some() => ChangeProblem::Refused,
            None => ChangeProblem::Failed,
        };
        ChangeAnswer::NotChanged(NotChanged::new(code, one_line(&in_short(error))))
    }

    /// The Machine that asks does not hear any more why nothing came of it, so the history has to
    /// say that. On this computer, the one who has pressed the key would see it.
    fn has_failed(&self, store: &mut Store, error: &anyhow::Error) {
        let Some(item) = &self.item else {
            return;
        };
        let (machine, kind) = (&self.request.payload.machine, EventKind::ChangeFailed);
        // Without it, the item only shows that it is still where it was.
        let _ = store
            .act_for(machine, Some(item.id), &[kind], 1)
            .and_then(|()| {
                let why = in_short(error);
                store.record_item_event(self.board.id, &item.key, kind, Some(&why))
            });
    }
}

/// Why something failed, without what the checks have printed.
fn in_short(error: &anyhow::Error) -> String {
    match error.downcast_ref::<Refusal>() {
        Some(Refusal::DodUnmet { key, failures }) => {
            let failures = failures.iter().map(|failure| {
                let text = failure.to_string();
                text.lines().next().unwrap_or_default().to_string()
            });
            let failures: Vec<String> = failures.collect();
            let failures = failures.join("; ");
            format!("{key} does not meet the Definition of Done: {failures}")
        }
        _ => match error.downcast_ref::<StoreError>() {
            // It already says all that its cause does.
            Some(StoreError::Transition(error)) => error.to_string(),
            _ => format!("{error:#}"),
        },
    }
}

/// What the human would see here as well.
fn notes_of(outcome: &MoveOutcome) -> Vec<String> {
    let warnings = outcome.warnings.iter().map(Message::to_string);
    let notices = outcome.review_notices.iter().map(ToString::to_string);
    let mut notes: Vec<String> = warnings.chain(notices).collect();
    notes.extend(still_open(&outcome.left_open));
    notes
}

fn still_open(left_open: &LeftOpen) -> Vec<String> {
    let messages = left_open.messages();
    messages.iter().map(Message::to_string).collect()
}

fn one_line(text: &str) -> String {
    text.split_whitespace().collect::<Vec<_>>().join(" ")
}
