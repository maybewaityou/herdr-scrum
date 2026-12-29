//! Messages from one Machine to another, which the Hub keeps until they have arrived.

use serde::Deserialize;
use serde_json::json;

use super::client::{Hub, Request};
use super::error::HubError;
use super::signature::Signed;

/// How many messages the Hub hands over or forgets at once.
pub const MESSAGES_AT_ONCE: usize = 100;

/// A message that the Hub has for this Machine. Nothing in it can be trusted before its
/// signature was verified.
#[derive(Debug, Clone, PartialEq, Eq, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Received {
    pub seq: u64,
    pub id: String,
    pub board_id: String,
    pub from: String,
    pub kind: String,
    pub sent_at: String,
    pub file: Option<String>,
    pub payload: String,
    pub signature: String,
}

/// What has become of a message that was to be taken back.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Withdrawn {
    Yes,
    /// The other Machine has it already.
    No,
    /// The Hub does not have it: it never got it, or a Machine has left the board since. So it
    /// is as good as taken back.
    Unknown,
}

impl Hub {
    /// Give the Hub a message. It does not matter if it has it already.
    ///
    /// Nothing is tried again here: whoever sends one still has it, and comes back later.
    pub fn send_message(&self, message: &Signed<'_>, signature: &str) -> Result<(), HubError> {
        let input = json!({
            "id": message.id,
            "boardId": message.board_id,
            "to": message.to,
            "kind": message.kind,
            "sentAt": message.sent_at,
            "file": message.file,
            "payload": message.payload,
            "signature": signature,
        });
        self.send("messages.send", &Request::Mutation(input))
            .map(|_| ())
    }

    /// The oldest messages for this Machine that were not [acknowledged](Self::acknowledge),
    /// in the order in which they are to be handled. There may be more if there are
    /// [`MESSAGES_AT_ONCE`].
    pub fn pending_messages(&self) -> Result<Vec<Received>, HubError> {
        let input = json!({ "limit": MESSAGES_AT_ONCE });
        let mut messages: Vec<Received> = self.ask("messages.pending", &Request::Query(input))?;
        messages.sort_by_key(|message| message.seq);
        Ok(messages)
    }

    /// Take back a message from this computer, unless the other Machine has got it already.
    /// It makes no difference if that has happened before.
    pub fn withdraw_message(&self, id: &str) -> Result<Withdrawn, HubError> {
        #[derive(Deserialize)]
        struct Data {
            withdrawn: bool,
        }

        let input = Request::Mutation(json!({ "id": id }));
        match self.ask::<Data>("messages.withdraw", &input) {
            Ok(Data { withdrawn: true }) => Ok(Withdrawn::Yes),
            Ok(Data { withdrawn: false }) => Ok(Withdrawn::No),
            Err(HubError::Refused { code, .. }) if code == "NOT_FOUND" => Ok(Withdrawn::Unknown),
            Err(error) => Err(error),
        }
    }

    /// Tell the Hub that it need not keep these any more, [`MESSAGES_AT_ONCE`] at most.
    pub fn acknowledge(&self, ids: &[String]) -> Result<(), HubError> {
        self.repeat("messages.ack", &Request::Mutation(json!({ "ids": ids })))
            .map(|_| ())
    }
}
