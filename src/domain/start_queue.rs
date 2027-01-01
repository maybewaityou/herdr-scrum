//! An item in the Start Queue: what it waits for, where it starts, and how the board says so.

use serde::{Deserialize, Serialize};

use super::machine_choice::{Lack, QueueChoice};
use super::{Message, Value, event_note};

/// What has become of an item in the Start Queue.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum StartState {
    Queued,
    Started,
    /// The human has to see to it.
    Failed,
    /// A human took it out, or it has left Ready.
    Cancelled,
}

impl StartState {
    pub fn parse(value: &str) -> Option<Self> {
        match value {
            "queued" => Some(Self::Queued),
            "started" => Some(Self::Started),
            "failed" => Some(Self::Failed),
            "cancelled" => Some(Self::Cancelled),
            _ => None,
        }
    }
}

/// The other Machine that an item in the Start Queue is dispatched to when its turn comes
/// (ADR 0005). It has room of its own.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct Destination {
    pub machine: String,
    /// Whether it is Offline, or nobody here knows how it is: nothing is dispatched to it now.
    pub waits_until_online: bool,
    /// Whether the human has sent it away. Then nothing is dispatched to it either.
    #[serde(
        rename = "waits_until_back",
        skip_serializing_if = "std::ops::Not::not"
    )]
    pub is_away: bool,
}

/// Work that an item depends on, and that is not in the Base Branch from which its agent would
/// begin: the branch of the other item has commits that are not merged.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct UnmergedWork {
    /// The key of the other item.
    pub item: String,
    pub branch: String,
    /// The one of the item that depends on it.
    pub base_branch: String,
}

impl UnmergedWork {
    /// What has to happen, to go into a list of what an item waits for.
    fn merge(&self) -> Message {
        Message::new(
            "the merge of {} ({}) into {}",
            [
                self.branch.clone(),
                self.item.clone(),
                self.base_branch.clone(),
            ],
        )
    }
}

/// A Ready item in the Start Queue: a human wants it started, and that happens once its
/// dependencies are Done and merged, and In Progress has room for it (ADR 0004).
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct QueuedStart {
    #[serde(skip)]
    pub id: i64,
    #[serde(skip)]
    pub item_id: i64,
    #[serde(skip)]
    pub state: StartState,
    /// The kind of agent that the human chose, such as `codex`.
    pub agent: String,
    /// The arguments they gave it, instead of those in the settings.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub agent_args: Option<Vec<String>>,
    /// The Herdr session it was queued in, where its agent is to work unless it has a
    /// [`Destination`].
    pub herdr_socket: String,
    pub queued_at: String,
    /// When some process set out to start the agent: it is the item's turn. One that is
    /// dispatched leaves the queue in that moment, so it only has this in a preview.
    pub starting_since: Option<String>,
    /// Since when it could have been the item's turn, had its Herdr session looked.
    #[serde(skip)]
    pub due_at: Option<String>,
    /// The items that have to be Done first.
    pub waits_for: Vec<String>,
    /// Those that are Done, but that a human still has to merge.
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub waits_for_merge: Vec<UnmergedWork>,
    /// How many items are before it that wait for nothing but room either, see
    /// [`count_ahead`](super::machine_choice::count_ahead).
    pub ahead: u32,
    /// `None` if its agent starts on this computer, or if there is a `choice`. That has both in
    /// a preview once it would be dispatched.
    #[serde(flatten)]
    pub destination: Option<Destination>,
    /// If no human has said on which Machine its agent starts, and the queue is to choose one.
    #[serde(rename = "machine_choice", skip_serializing_if = "Option::is_none")]
    pub choice: Option<QueueChoice>,
    /// The Machine that the item was handed over from, as long as it is to say how far the work
    /// has come. That does not take long, so the item keeps its place in the meantime.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub awaits_work_from: Option<String>,
}

impl QueuedStart {
    /// What the human is told when nobody has got to starting the agent.
    pub const INTERRUPTED: &str = "starting its agent was interrupted";

    /// What they are told when an item that this one waited for will not be Done.
    pub const CANCELLED: &str = "{}, which it waited for, was cancelled";
    pub const ARCHIVED: &str = "{}, which it waited for, was archived before it was Done";
    pub const TRANSFERRED: &str =
        "{}, which it waited for, was moved to another board before it was Done";

    /// Whether the item is still in the queue, also while its agent is being started.
    pub fn is_open(&self) -> bool {
        self.state == StartState::Queued
    }

    /// Whether it is the item's turn, and somebody is starting its agent.
    pub fn is_starting(&self) -> bool {
        self.is_open() && self.starting_since.is_some()
    }

    /// Whether the item has to wait for others to be Done, or to be merged after that.
    pub fn has_open_dependencies(&self) -> bool {
        !self.waits_for.is_empty() || !self.waits_for_merge.is_empty()
    }

    /// The items that are Done and still have to be merged, by their keys.
    pub fn unmerged_items(&self) -> String {
        let items = self.waits_for_merge.iter().map(|work| work.item.as_str());
        items.collect::<Vec<_>>().join(", ")
    }

    /// What the history says about an item that is queued and waits for others.
    pub fn dependencies_note(&self) -> Option<Message> {
        if !self.waits_for.is_empty() {
            let keys = self.waits_for.join(", ");
            return Some(Message::new(event_note::WAITS_FOR_ITEMS, [keys]));
        }
        let base = self.waits_for_merge.first()?.base_branch.clone();
        let items = self.unmerged_items();
        Some(Message::new(event_note::WAITS_FOR_MERGE, [items, base]))
    }

    /// What the human can do about the item called `key` if they have merged what it waits for in
    /// a way that Git cannot tell. `None` if it does not wait for that.
    pub fn if_merged_unseen(&self, key: &str) -> Option<Message> {
        let waits = self.is_open() && !self.is_starting() && !self.waits_for_merge.is_empty();
        waits.then(|| Message::new(MERGED_UNSEEN, [key.to_string()]))
    }

    /// The other Machine that it is for.
    pub fn machine(&self) -> Option<&str> {
        let destination = self.destination.as_ref();
        destination.map(|destination| destination.machine.as_str())
    }

    /// Whether it cannot be dispatched now, however much room its Machine has: that is Offline.
    pub fn waits_until_online(&self) -> bool {
        let destination = self.destination.as_ref();
        destination.is_some_and(|destination| destination.waits_until_online)
    }

    /// The same because the human has sent its Machine away.
    pub fn waits_until_back(&self) -> bool {
        let destination = self.destination.as_ref();
        destination.is_some_and(|destination| destination.is_away)
    }

    /// Whether it is not started yet because more of the work on it is about to come.
    pub fn awaits_work(&self) -> bool {
        self.awaits_work_from.is_some()
    }

    /// Whether it waits for nothing but room.
    pub fn waits_for_room(&self) -> bool {
        let can_take_it = match &self.choice {
            Some(choice) => {
                choice.now.is_none() && matches!(choice.waits_for, None | Some(Lack::Room))
            }
            None => !self.waits_until_online() && !self.waits_until_back(),
        };
        let has_all = !self.has_open_dependencies() && !self.awaits_work();
        !self.is_starting() && has_all && can_take_it
    }

    /// Whether the next place on this computer is for this item: it is next in turn here, or it
    /// waits for the last work of another Machine and keeps that place in the meantime. One that
    /// still waits for a dependency lets later ones pass. `here` is the name of this computer.
    pub fn holds_place_here(&self, here: Option<&str>) -> bool {
        let has_all = !self.has_open_dependencies();
        if !self.is_open() || self.is_starting() || !has_all {
            return false;
        }
        match &self.choice {
            Some(choice) => here.is_some() && choice.now.as_deref() == here,
            None => self.destination.is_none() && (self.waits_for_room() || self.awaits_work()),
        }
    }

    /// Whether it keeps the next place on the other Machine called `machine` while it waits for
    /// the last work. Unlike [`Self::holds_place_here`], this is only about a place that is kept
    /// and not one that it could take now.
    pub fn keeps_place_at(&self, machine: &str) -> bool {
        let keeps = self.is_open()
            && !self.is_starting()
            && !self.has_open_dependencies()
            && self.awaits_work();
        if !keeps {
            return false;
        }
        match &self.choice {
            Some(choice) => choice.now.as_deref() == Some(machine),
            None => self.machine() == Some(machine),
        }
    }

    /// Whether it may be dispatched one day: it is for another Machine, or the queue may choose
    /// one. This is over once somebody is starting its agent on this computer.
    pub fn may_start_elsewhere(&self) -> bool {
        self.destination.is_some() || self.choice.is_some() && !self.is_starting()
    }

    /// The Machine that the queue would choose now, if it is the turn of the item.
    pub fn next_machine(&self) -> Option<&str> {
        let has_all = !self.has_open_dependencies() && !self.awaits_work();
        let is_turn = self.is_open() && !self.is_starting() && has_all;
        let choice = self.choice.as_ref().filter(|_| is_turn)?;
        choice.now.as_deref()
    }

    /// That the queue chooses the Machine, and which one it has chosen or would choose now.
    /// `None` if this is not up to it.
    pub fn chosen(&self) -> Option<Message> {
        let choice = self.choice.as_ref()?;
        Some(match &choice.now {
            Some(machine) if self.is_starting() => {
                Message::new("{}, chosen by the queue", [machine.clone()])
            }
            Some(machine) => Message::new("chosen by the queue, now {}", [machine.clone()]),
            None => Message::new("chosen by the queue", []),
        })
    }

    /// [`Self::chosen`] for whoever has just read [`Self::standing`] or the like, which may have
    /// named the Machine already.
    pub fn chosen_as_well(&self) -> Option<Message> {
        if self.machine().or(self.next_machine()).is_some() {
            return self
                .choice
                .as_ref()
                .map(|_| Message::new("chosen by the queue", []));
        }
        self.chosen()
    }

    /// What the item waits for, or what became of it.
    pub fn standing(&self) -> Message {
        match self.state {
            StartState::Queued => {}
            StartState::Started => {
                return match self.machine() {
                    Some(machine) => Message::new("dispatched to {}", [machine.to_string()]),
                    None => Message::new("its agent was started", []),
                };
            }
            StartState::Failed => return Message::new("its agent was not started", []),
            StartState::Cancelled => return Message::new("taken out of the start queue", []),
        }
        if self.is_starting() {
            return Message::new("starting its agent", []);
        }
        self.waiting(&Waits {
            for_items: "queued to start · waits for {}",
            for_room: "queued to start · next once In Progress has room",
            for_room_behind: "queued to start · waits for room, {} ahead",
            there_for_items: "queued to start on {} · waits for {}",
            for_work: "queued to start · waits for the last work from {}",
            until_online: "queued to start on {} · waits until it is online",
            until_back: "queued to start on {} · waits until it is back",
            for_room_there: "queued to start on {} · next once it has room",
            for_room_there_behind: "queued to start on {} · waits for room there, {} ahead",
            next_on: "queued to start · goes to {} next",
            for_room_anywhere: "queued to start · next once a machine has room",
            for_room_anywhere_behind: "queued to start · waits until a machine has room, {} ahead",
            until_any_online: "queued to start · waits until a machine is online",
            for_any_machine: "queued to start · no machine takes it",
            for_a_machine: "queued to start · waits for a machine",
        })
    }

    /// The same for a human who wants the item started, although it is in the queue already.
    pub fn already(&self) -> Message {
        if self.is_starting() {
            return Message::new("starting already", []);
        }
        self.waiting(&Waits {
            for_items: "already queued · waits for {}",
            for_room: "already queued · next once In Progress has room",
            for_room_behind: "already queued · waits for room, {} ahead",
            there_for_items: "already queued for {} · waits for {}",
            for_work: "already queued · waits for the last work from {}",
            until_online: "already queued for {} · waits until it is online",
            until_back: "already queued for {} · waits until it is back",
            for_room_there: "already queued for {} · next once it has room",
            for_room_there_behind: "already queued for {} · waits for room there, {} ahead",
            next_on: "already queued · goes to {} next",
            for_room_anywhere: "already queued · next once a machine has room",
            for_room_anywhere_behind: "already queued · waits until a machine has room, {} ahead",
            until_any_online: "already queued · waits until a machine is online",
            for_any_machine: "already queued · no machine takes it",
            for_a_machine: "already queued · waits for a machine",
        })
    }

    /// What will become of an item that is about to be queued.
    pub fn outlook(&self) -> Message {
        if self.is_starting() {
            return match self.machine() {
                Some(machine) => Message::new("starts now on {}", [machine.to_string()]),
                None => Message::new("starts now", []),
            };
        }
        self.waiting(&Waits {
            for_items: "waits for {}",
            for_room: "waits until In Progress has room",
            for_room_behind: "waits until In Progress has room, {} ahead",
            there_for_items: "for {}, waits for {}",
            for_work: "waits for the last work from {}",
            until_online: "waits until {} is online",
            until_back: "waits until {} is back",
            for_room_there: "waits until {} has room",
            for_room_there_behind: "waits until {} has room, {} ahead",
            next_on: "goes to {} next",
            for_room_anywhere: "waits until a machine has room",
            for_room_anywhere_behind: "waits until a machine has room, {} ahead",
            until_any_online: "waits until a machine is online",
            for_any_machine: "no machine takes it",
            for_a_machine: "waits for a machine",
        })
    }

    /// The items that have to be Done, and then the merges.
    fn dependencies(&self) -> Value {
        let items = self.waits_for.iter().map(Message::verbatim);
        let merges = self.waits_for_merge.iter().map(UnmergedWork::merge);
        Value::joined(items.chain(merges).collect(), ", ")
    }

    fn waiting(&self, says: &Waits) -> Message {
        let ahead = self.ahead.to_string();
        if let Some(machine) = self.awaits_work_from.clone() {
            return Message::new(says.for_work, [machine]);
        }
        if let Some(choice) = &self.choice {
            return match (&choice.now, choice.waits_for) {
                _ if self.has_open_dependencies() => {
                    Message::parts(says.for_items, vec![self.dependencies()])
                }
                (Some(machine), _) => Message::new(says.next_on, [machine.clone()]),
                (None, Some(Lack::Room)) if self.ahead > 0 => {
                    Message::new(says.for_room_anywhere_behind, [ahead])
                }
                (None, Some(Lack::Room)) => Message::new(says.for_room_anywhere, []),
                (None, Some(Lack::Online)) => Message::new(says.until_any_online, []),
                (None, Some(Lack::Machine)) => Message::new(says.for_any_machine, []),
                (None, None) => Message::new(says.for_a_machine, []),
            };
        }
        let Some(machine) = self.machine().map(str::to_string) else {
            return if self.has_open_dependencies() {
                Message::parts(says.for_items, vec![self.dependencies()])
            } else if self.ahead == 0 {
                Message::new(says.for_room, [])
            } else {
                Message::new(says.for_room_behind, [ahead])
            };
        };
        if self.has_open_dependencies() {
            Message::parts(
                says.there_for_items,
                vec![machine.into(), self.dependencies()],
            )
        } else if self.waits_until_back() {
            Message::new(says.until_back, [machine])
        } else if self.waits_until_online() {
            Message::new(says.until_online, [machine])
        } else if self.ahead == 0 {
            Message::new(says.for_room_there, [machine])
        } else {
            Message::new(says.for_room_there_behind, [machine, ahead])
        }
    }
}

/// Git compares commits. After a squash or a cherry-pick, those of the branch are nowhere else.
const MERGED_UNSEEN: &str = "after a squash or a cherry-pick, Git cannot tell that it is merged: \
                             `herdr-scrum item start {}` starts the item anyway";

/// How to say what an item waits for: other items, or room, which can have others before it.
/// `there` is for one that has a [`Destination`], whose name comes first.
struct Waits {
    for_items: &'static str,
    for_room: &'static str,
    for_room_behind: &'static str,
    there_for_items: &'static str,
    /// The name is that of the Machine that has had the item.
    for_work: &'static str,
    until_online: &'static str,
    until_back: &'static str,
    for_room_there: &'static str,
    for_room_there_behind: &'static str,
    /// The rest is for one that the queue chooses a Machine for.
    next_on: &'static str,
    for_room_anywhere: &'static str,
    for_room_anywhere_behind: &'static str,
    until_any_online: &'static str,
    for_any_machine: &'static str,
    /// Nobody knows here what no Machine has.
    for_a_machine: &'static str,
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn it_says_what_the_item_waits_for() {
        let mut queued = QueuedStart {
            id: 1,
            item_id: 1,
            state: StartState::Queued,
            agent: "claude".to_string(),
            agent_args: None,
            herdr_socket: String::new(),
            queued_at: String::new(),
            starting_since: None,
            due_at: None,
            waits_for: vec!["S-1".to_string(), "S-2".to_string()],
            waits_for_merge: Vec::new(),
            ahead: 2,
            destination: None,
            choice: None,
            awaits_work_from: None,
        };
        let mut says = |change: fn(&mut QueuedStart)| {
            change(&mut queued);
            [queued.standing(), queued.already(), queued.outlook()]
                .map(|message| message.to_string())
        };
        assert_eq!(
            says(|_| ()),
            [
                "queued to start · waits for S-1, S-2",
                "already queued · waits for S-1, S-2",
                "waits for S-1, S-2"
            ]
        );
        assert_eq!(
            says(|queued| queued.waits_for.clear()),
            [
                "queued to start · waits for room, 2 ahead",
                "already queued · waits for room, 2 ahead",
                "waits until In Progress has room, 2 ahead"
            ]
        );
        assert_eq!(
            says(|queued| queued.ahead = 0),
            [
                "queued to start · next once In Progress has room",
                "already queued · next once In Progress has room",
                "waits until In Progress has room"
            ]
        );
        assert_eq!(
            says(|queued| queued.starting_since = Some(String::new())),
            ["starting its agent", "starting already", "starts now"]
        );
        // Whoever has looked at it before is told what became of it.
        assert_eq!(
            says(|queued| queued.state = StartState::Started)[0],
            "its agent was started"
        );
    }

    #[test]
    fn it_says_which_machine_an_item_waits_for() {
        let mut queued = QueuedStart {
            id: 1,
            item_id: 1,
            state: StartState::Queued,
            agent: "claude".to_string(),
            agent_args: None,
            herdr_socket: String::new(),
            queued_at: String::new(),
            starting_since: None,
            due_at: None,
            waits_for: vec!["S-20".to_string()],
            waits_for_merge: Vec::new(),
            ahead: 1,
            destination: Some(Destination {
                machine: "mini".to_string(),
                waits_until_online: true,
                is_away: false,
            }),
            choice: None,
            awaits_work_from: None,
        };
        let mut says = |change: fn(&mut QueuedStart)| {
            change(&mut queued);
            [queued.standing(), queued.already(), queued.outlook()]
                .map(|message| message.to_string())
        };
        // The Machine only matters once the items are Done.
        assert_eq!(
            says(|_| ()),
            [
                "queued to start on mini · waits for S-20",
                "already queued for mini · waits for S-20",
                "for mini, waits for S-20"
            ]
        );
        assert_eq!(
            says(|queued| queued.waits_for.clear()),
            [
                "queued to start on mini · waits until it is online",
                "already queued for mini · waits until it is online",
                "waits until mini is online"
            ]
        );
        let is_online = |queued: &mut QueuedStart| {
            let there = queued.destination.as_mut().expect("a machine");
            there.waits_until_online = false;
        };
        assert_eq!(
            says(is_online),
            [
                "queued to start on mini · waits for room there, 1 ahead",
                "already queued for mini · waits for room there, 1 ahead",
                "waits until mini has room, 1 ahead"
            ]
        );
        assert_eq!(
            says(|queued| queued.ahead = 0),
            [
                "queued to start on mini · next once it has room",
                "already queued for mini · next once it has room",
                "waits until mini has room"
            ]
        );
        assert_eq!(
            says(|queued| queued.starting_since = Some(String::new()))[2],
            "starts now on mini"
        );
        assert_eq!(
            says(|queued| queued.state = StartState::Started)[0],
            "dispatched to mini"
        );
    }

    #[test]
    fn it_says_which_branch_has_to_be_merged_and_where() {
        let unmerged = |item: &str| UnmergedWork {
            item: item.to_string(),
            branch: format!("scrum/demo/{}", item.to_lowercase()),
            base_branch: "main".to_string(),
        };
        let mut queued = QueuedStart {
            id: 1,
            item_id: 1,
            state: StartState::Queued,
            agent: "claude".to_string(),
            agent_args: None,
            herdr_socket: String::new(),
            queued_at: String::new(),
            starting_since: None,
            due_at: None,
            waits_for: vec!["S-3".to_string()],
            waits_for_merge: vec![unmerged("S-1")],
            ahead: 0,
            destination: None,
            choice: None,
            awaits_work_from: None,
        };
        let merge = "the merge of scrum/demo/s-1 (S-1) into main";
        assert_eq!(
            queued.outlook().to_string(),
            format!("waits for S-3, {merge}")
        );
        let note = |queued: &QueuedStart| queued.dependencies_note().map(|note| note.to_string());
        assert_eq!(note(&queued).as_deref(), Some("waits for S-3"));

        queued.waits_for.clear();
        assert!(queued.has_open_dependencies() && !queued.waits_for_room());
        assert_eq!(
            [queued.standing(), queued.already(), queued.outlook()].map(|says| says.to_string()),
            [
                format!("queued to start · waits for {merge}"),
                format!("already queued · waits for {merge}"),
                format!("waits for {merge}"),
            ]
        );
        assert_eq!(
            queued
                .if_merged_unseen("S-2")
                .expect("a way out")
                .to_string(),
            "after a squash or a cherry-pick, Git cannot tell that it is merged: \
             `herdr-scrum item start S-2` starts the item anyway"
        );
        let json = serde_json::to_value(&queued).expect("json");
        assert_eq!(
            json["waits_for_merge"],
            serde_json::json!([
                { "item": "S-1", "branch": "scrum/demo/s-1", "base_branch": "main" }
            ])
        );

        queued.choice = Some(QueueChoice::default());
        assert_eq!(queued.outlook().to_string(), format!("waits for {merge}"));
        queued.choice = None;
        queued.destination = Some(Destination {
            machine: "mini".to_string(),
            waits_until_online: true,
            is_away: false,
        });
        queued.waits_for_merge.push(unmerged("S-4"));
        assert_eq!(
            queued.standing().to_string(),
            format!(
                "queued to start on mini · waits for {merge}, the merge of scrum/demo/s-4 (S-4) \
                 into main"
            )
        );
        assert_eq!(
            note(&queued).as_deref(),
            Some("waits until S-1, S-4 is merged into main")
        );

        queued.starting_since = Some(String::new());
        assert_eq!(queued.if_merged_unseen("S-2"), None);
        queued.waits_for_merge.clear();
        assert_eq!(note(&queued), None);
    }

    /// Programs that read it know nothing of Machines on most boards.
    #[test]
    fn only_an_item_for_another_machine_names_one_in_json() {
        let mut queued = QueuedStart {
            id: 1,
            item_id: 1,
            state: StartState::Queued,
            agent: "claude".to_string(),
            agent_args: None,
            herdr_socket: "/tmp/herdr.sock".to_string(),
            queued_at: "2026-12-29T08:00:00Z".to_string(),
            starting_since: None,
            due_at: None,
            waits_for: Vec::new(),
            waits_for_merge: Vec::new(),
            ahead: 0,
            destination: None,
            choice: None,
            awaits_work_from: None,
        };
        let mut expected = serde_json::json!({
            "agent": "claude",
            "herdr_socket": "/tmp/herdr.sock",
            "queued_at": "2026-12-29T08:00:00Z",
            "starting_since": null,
            "waits_for": [],
            "ahead": 0,
        });
        let json = |queued: &QueuedStart| serde_json::to_value(queued).expect("json");
        assert_eq!(json(&queued), expected);
        queued.destination = Some(Destination {
            machine: "mini".to_string(),
            waits_until_online: false,
            is_away: false,
        });
        expected["machine"] = "mini".into();
        expected["waits_until_online"] = false.into();
        assert_eq!(json(&queued), expected);
    }

    /// One that waits for its work keeps its place, but is not started yet.
    #[test]
    fn one_that_waits_for_its_work_keeps_the_place_but_is_not_started() {
        let mut queued = QueuedStart {
            id: 1,
            item_id: 1,
            state: StartState::Queued,
            agent: "claude".to_string(),
            agent_args: None,
            herdr_socket: String::new(),
            queued_at: String::new(),
            starting_since: None,
            due_at: None,
            waits_for: Vec::new(),
            waits_for_merge: Vec::new(),
            ahead: 0,
            destination: None,
            choice: Some(QueueChoice {
                now: Some("mini".to_string()),
                ..QueueChoice::default()
            }),
            awaits_work_from: Some("air".to_string()),
        };
        assert!(queued.holds_place_here(Some("mini")));
        assert!(!queued.holds_place_here(Some("air")));
        assert_eq!(queued.next_machine(), None, "dispatch waits for the work");
        assert_eq!(
            queued.standing().to_string(),
            "queued to start · waits for the last work from air"
        );
        assert!(queued.keeps_place_at("mini"));
        assert!(!queued.keeps_place_at("air"));

        // Once its work is there, it is next as usual.
        queued.awaits_work_from = None;
        assert_eq!(queued.next_machine(), Some("mini"));
        assert!(queued.holds_place_here(Some("mini")));
        assert!(
            !queued.keeps_place_at("mini"),
            "it goes on, it does not wait"
        );

        // What waits for a dependency lets later items pass.
        queued.waits_for = vec!["S-9".to_string()];
        assert!(!queued.holds_place_here(Some("mini")));
        assert_eq!(queued.next_machine(), None);
    }

    #[test]
    fn it_says_that_the_queue_chooses_the_machine_and_what_that_lacks() {
        let mut queued = QueuedStart {
            id: 1,
            item_id: 1,
            state: StartState::Queued,
            agent: "claude".to_string(),
            agent_args: None,
            herdr_socket: String::new(),
            queued_at: String::new(),
            starting_since: None,
            due_at: None,
            waits_for: vec!["S-20".to_string()],
            waits_for_merge: Vec::new(),
            ahead: 0,
            destination: None,
            choice: Some(QueueChoice {
                now: Some("air".to_string()),
                ..QueueChoice::default()
            }),
            awaits_work_from: None,
        };
        let mut says = |change: fn(&mut QueuedStart)| {
            change(&mut queued);
            let chosen = queued.chosen().expect("up to the queue");
            [
                chosen,
                queued.standing(),
                queued.already(),
                queued.outlook(),
            ]
            .map(|message| message.to_string())
        };
        let lacks = |queued: &mut QueuedStart, lack| {
            let waits_for = Some(lack);
            queued.choice = Some(QueueChoice {
                waits_for,
                ..QueueChoice::default()
            });
        };
        assert_eq!(
            says(|_| ()),
            [
                "chosen by the queue, now air",
                "queued to start · waits for S-20",
                "already queued · waits for S-20",
                "waits for S-20"
            ]
        );
        assert_eq!(
            says(|queued| queued.waits_for.clear()),
            [
                "chosen by the queue, now air",
                "queued to start · goes to air next",
                "already queued · goes to air next",
                "goes to air next"
            ]
        );
        assert_eq!(
            says(|queued| queued.starting_since = Some(String::new())),
            [
                "air, chosen by the queue",
                "starting its agent",
                "starting already",
                "starts now"
            ]
        );
        queued.starting_since = None;
        lacks(&mut queued, Lack::Room);
        assert_eq!(
            queued.chosen().expect("a choice").to_string(),
            "chosen by the queue"
        );
        let mut standing = |lack, ahead| {
            lacks(&mut queued, lack);
            queued.ahead = ahead;
            [queued.standing(), queued.already(), queued.outlook()]
                .map(|message| message.to_string())
        };
        assert_eq!(
            standing(Lack::Room, 0),
            [
                "queued to start · next once a machine has room",
                "already queued · next once a machine has room",
                "waits until a machine has room"
            ]
        );
        assert_eq!(
            standing(Lack::Room, 2),
            [
                "queued to start · waits until a machine has room, 2 ahead",
                "already queued · waits until a machine has room, 2 ahead",
                "waits until a machine has room, 2 ahead"
            ]
        );
        assert_eq!(
            standing(Lack::Online, 2),
            [
                "queued to start · waits until a machine is online",
                "already queued · waits until a machine is online",
                "waits until a machine is online"
            ]
        );
        assert_eq!(
            standing(Lack::Machine, 0),
            [
                "queued to start · no machine takes it",
                "already queued · no machine takes it",
                "no machine takes it"
            ]
        );
        // On the copy of a board, nobody knows the settings.
        queued.choice = Some(QueueChoice::default());
        assert_eq!(
            queued.standing().to_string(),
            "queued to start · waits for a machine"
        );
        let json = serde_json::to_value(&queued).expect("json");
        let unknown = serde_json::json!({ "now": null, "waits_for": null });
        assert_eq!(json["machine_choice"], unknown);
        lacks(&mut queued, Lack::Online);
        let json = serde_json::to_value(&queued).expect("json");
        assert_eq!(json["machine_choice"]["waits_for"], "online");
    }
}
