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
    /// The Herdr session it was queued in, where its agent is to work.
    pub herdr_socket: String,
    pub queued_at: String,
    /// When some process set out to start the agent: it is the item's turn.
    pub starting_since: Option<String>,
    /// Since when it could have been the item's turn, had its Herdr session looked.
    #[serde(skip)]
    pub due_at: Option<String>,
    /// The items that have to be Done first.
    pub waits_for: Vec<String>,
    /// How many items are before it that wait for nothing but room either.
    pub ahead: u32,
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

    /// What the item waits for, or what became of it.
    pub fn standing(&self) -> Message {
        match self.state {
            StartState::Queued => {}
            StartState::Started => return Message::new("its agent was started", []),
            StartState::Failed => return Message::new("its agent was not started", []),
            StartState::Cancelled => return Message::new("taken out of the start queue", []),
        }
        if self.is_starting() {
            return Message::new("starting its agent", []);
        }
        if self.has_open_dependencies() {
            let keys = self.waits_for.join(", ");
            return Message::new("queued to start · waits for {}", [keys]);
        }
        match self.ahead {
            0 => Message::new("queued to start · next once In Progress has room", []),
            ahead => {
                let ahead = ahead.to_string();
                Message::new("queued to start · waits for room, {} ahead", [ahead])
            }
        }
    }

    /// The same for a human who wants the item started, although it is in the queue already.
    pub fn already(&self) -> Message {
        if self.is_starting() {
            return Message::new("starting already", []);
        }
        if self.has_open_dependencies() {
            return Message::new("already queued · waits for {}", [self.waits_for.join(", ")]);
        }
        match self.ahead {
            0 => Message::new("already queued · next once In Progress has room", []),
            ahead => {
                let ahead = ahead.to_string();
                Message::new("already queued · waits for room, {} ahead", [ahead])
            }
        }
    }

    /// What will become of an item that is about to be queued.
    pub fn outlook(&self) -> Message {
        if self.is_starting() {
            return Message::new("starts now", []);
        }
        if self.has_open_dependencies() {
            return Message::new("waits for {}", [self.waits_for.join(", ")]);
        }
        match self.ahead {
            0 => Message::new("waits until In Progress has room", []),
            ahead => {
                let ahead = ahead.to_string();
                Message::new("waits until In Progress has room, {} ahead", [ahead])
            }
        }
    }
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
}
