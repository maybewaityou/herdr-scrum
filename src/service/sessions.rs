//! Herdr sessions other than the one that this process is in.
//!
//! Every session looks after its own items. Once one has ended nobody does that any more,
//! so whichever session notices takes its place (ADR 0002 to 0004). There are two rules,
//! because the socket of a session also goes away for a moment while an update of Herdr
//! hands its panes over to a new server, and the agents in them go on:
//!
//! - What is only waiting to be started goes on here at once ([`has_ended`]). An agent that
//!   may still be alive takes no harm from that.
//! - Its agents only count as gone after nobody could reach the session for about two
//!   minutes ([`gone_sessions`]), for as long as the queues wait for another session.
//!
//! Either way the item stays one of that session. Over here, the ids of its tab, pane and
//! workspace are somebody else's.

use std::cell::OnceCell;
use std::io::ErrorKind;
use std::os::unix::net::UnixStream;

use super::auto_review::tab::is_overdue;
use crate::herdr::Herdr;
use crate::store::{Store, StoreError};

/// Whether nothing listens on `socket`, as far as this process can see.
pub(super) fn is_closed(socket: &str) -> bool {
    UnixStream::connect(socket).err().is_some_and(|error| {
        matches!(
            error.kind(),
            ErrorKind::NotFound | ErrorKind::ConnectionRefused
        )
    })
}

/// Whether nothing listens on `socket` any more. A sandbox may hide the socket; it also
/// hides the one of this session then.
pub(super) fn has_ended(herdr: &Herdr, socket: &str) -> bool {
    OtherSessions::new(herdr).has_ended(socket)
}

/// [`has_ended`] for several sessions or items. Herdr is asked once at most.
pub(super) struct OtherSessions<'a> {
    herdr: &'a Herdr,
    /// Whether this session answers, so that no sandbox hides the others.
    answers: OnceCell<bool>,
}

impl<'a> OtherSessions<'a> {
    pub(super) fn new(herdr: &'a Herdr) -> Self {
        Self {
            herdr,
            answers: OnceCell::new(),
        }
    }

    fn has_ended(&self, socket: &str) -> bool {
        is_closed(socket) && self.answers()
    }

    /// Whether no agent can be started on this computer for what belongs to `socket`: that
    /// session cannot be reached, nor can this one, which would take its place.
    pub(super) fn is_unreachable(&self, socket: &str) -> bool {
        is_closed(socket) && !self.answers()
    }

    fn answers(&self) -> bool {
        *self.answers.get_or_init(|| self.herdr.workspaces().is_ok())
    }

    /// Whether this process may do what is up to the session `other`: that is `None` for
    /// this session itself, and otherwise one that has to have ended.
    pub(super) fn is_ours(&self, other: Option<&str>) -> bool {
        other.is_none_or(|socket| self.has_ended(socket))
    }
}

/// The other sessions that items wait for an agent of, but whose agents are gone, by their
/// sockets.
///
/// Every sync calls this, one at a time, and only after Herdr has answered it: this takes
/// down since when a session cannot be reached, and nobody may do so who cannot see it.
pub(super) fn gone_sessions(store: &mut Store) -> Result<Vec<String>, StoreError> {
    let mut closed = store.awaited_sessions()?;
    closed.retain(|socket| is_closed(socket));
    let mut gone = store.record_unreachable_sessions(&closed)?;
    gone.retain(|(_, since)| is_overdue(Some(since)));
    Ok(gone.into_iter().map(|(socket, _)| socket).collect())
}
