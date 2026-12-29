use serde::Serialize;

use super::Message;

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
}

/// A Ready item in the Start Queue: a human wants it started, and that happens once its
/// dependencies are Done and In Progress has room for it (ADR 0004).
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
    /// How many items for the same Machine are before it that wait for nothing but room
    /// there either.
    pub ahead: u32,
    /// `None` if its agent starts on this computer.
    #[serde(flatten)]
    pub destination: Option<Destination>,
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

    /// Whether the item has to wait for others to be Done.
    pub fn has_open_dependencies(&self) -> bool {
        !self.waits_for.is_empty()
    }

    /// The other Machine that it is for.
    pub fn machine(&self) -> Option<&str> {
        let destination = self.destination.as_ref();
        destination.map(|destination| destination.machine.as_str())
    }

    /// Whether it cannot be dispatched now, however much room its Machine has.
    pub fn waits_until_online(&self) -> bool {
        let destination = self.destination.as_ref();
        destination.is_some_and(|destination| destination.waits_until_online)
    }

    /// Whether it waits for nothing but room.
    pub fn waits_for_room(&self) -> bool {
        !self.is_starting() && !self.has_open_dependencies() && !self.waits_until_online()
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
            until_online: "queued to start on {} · waits until it is online",
            for_room_there: "queued to start on {} · next once it has room",
            for_room_there_behind: "queued to start on {} · waits for room there, {} ahead",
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
            until_online: "already queued for {} · waits until it is online",
            for_room_there: "already queued for {} · next once it has room",
            for_room_there_behind: "already queued for {} · waits for room there, {} ahead",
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
            until_online: "waits until {} is online",
            for_room_there: "waits until {} has room",
            for_room_there_behind: "waits until {} has room, {} ahead",
        })
    }

    fn waiting(&self, says: &Waits) -> Message {
        let (items, ahead) = (self.waits_for.join(", "), self.ahead.to_string());
        let Some(machine) = self.machine().map(str::to_string) else {
            return if self.has_open_dependencies() {
                Message::new(says.for_items, [items])
            } else if self.ahead == 0 {
                Message::new(says.for_room, [])
            } else {
                Message::new(says.for_room_behind, [ahead])
            };
        };
        if self.has_open_dependencies() {
            Message::new(says.there_for_items, [machine, items])
        } else if self.waits_until_online() {
            Message::new(says.until_online, [machine])
        } else if self.ahead == 0 {
            Message::new(says.for_room_there, [machine])
        } else {
            Message::new(says.for_room_there_behind, [machine, ahead])
        }
    }
}

/// How to say what an item waits for: other items, or room, which can have others before it.
/// `there` is for one that has a [`Destination`], whose name comes first.
struct Waits {
    for_items: &'static str,
    for_room: &'static str,
    for_room_behind: &'static str,
    there_for_items: &'static str,
    until_online: &'static str,
    for_room_there: &'static str,
    for_room_there_behind: &'static str,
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
            ahead: 2,
            destination: None,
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
            ahead: 1,
            destination: Some(Destination {
                machine: "mini".to_string(),
                waits_until_online: true,
            }),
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
            ahead: 0,
            destination: None,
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
        });
        expected["machine"] = "mini".into();
        expected["waits_until_online"] = false.into();
        assert_eq!(json(&queued), expected);
    }
}
