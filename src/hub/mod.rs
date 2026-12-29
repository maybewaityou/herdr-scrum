//! The client of the Hub, the service through which Machines see the same Board.
//!
//! It speaks the protocol that `docs/protocol.md` of the project herdr-scrum-hub defines:
//! what is sent, how each error is to be answered, and what a connection code holds. A
//! change to the protocol starts there.

mod boards;
mod client;
mod code;
mod credentials;
mod error;
mod events;
mod files;
mod messages;
mod secret;
mod signature;

pub use boards::{COPY_FORMAT, ListedBoard, OfferedCopy};
pub use client::{CheckedIn, Hub, PROTOCOL};
pub use code::{ConnectionCode, HubUrl};
pub use credentials::Credentials;
pub use error::HubError;
pub use events::{Listener, ListenerEnded, Pace, Signal};
pub use files::{Arrived, LARGEST_FILE, is_sha256, sha256};
pub use messages::{MESSAGES_AT_ONCE, Received, Withdrawn};
pub use secret::Secret;
pub use signature::{SignatureError, Signed};
