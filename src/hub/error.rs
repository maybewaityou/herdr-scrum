//! Why the Hub did not do what it was asked for, and what the human can do about it.

use serde_json::Value;

use super::client::PROTOCOL;
use crate::domain::HubStop;

/// Why the Hub did not do what it was asked for, and what to do about it. The protocol
/// lists the codes; what else can go wrong is [temporary](Self::is_temporary) or has a
/// variant of its own.
///
/// None of them contains the token or the key.
#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
pub enum HubError {
    #[error(
        "the hub does not accept this computer any more: its token is wrong or was revoked; \
         get a new connection code and run `herdr-scrum hub connect CODE`"
    )]
    Revoked,

    #[error("{}", protocol_advice(.min, .max))]
    ProtocolUnsupported { min: Option<u32>, max: Option<u32> },

    #[error("only the first machine can add and remove others; run this command there")]
    NotFirstMachine,

    #[error("only the main machine of the board can do this; do it there")]
    NotMainMachine,

    #[error("this computer has not joined the board, or the board is not shared any more")]
    NotJoined,

    #[error(
        "the hub already has a machine with this name; choose another name, or run \
         `herdr-scrum hub revoke NAME` first"
    )]
    MachineNameTaken,

    #[error(
        "another machine already shares a board with this name; run `herdr-scrum boards unshare` \
         for it there first"
    )]
    AlreadyShared,

    #[error("a file that belongs to this is not completely uploaded yet; upload it first")]
    FileIncomplete,

    /// Either the Hub does not have the copy that was confirmed, or the one that was handed over
    /// is older than what it has.
    #[error(
        "the hub has another copy of this board than the one that this computer sent last; it gets \
         a new one soon"
    )]
    NotCurrentCopy,

    /// What has arrived there is not what its SHA-256 says, twice in a row.
    #[error(
        "a file has arrived damaged at the hub, and once more when it was sent again; check the \
         network and the disks of both computers"
    )]
    FileMismatch,

    /// The Hub only keeps a Replaced Copy for a while. One from before that deletes it at once.
    #[error("the hub does not have this file any more; it may have a newer one")]
    FileGone,

    /// Its SHA-256 is not the one that it was asked for by.
    #[error(
        "the file that the hub has sent is damaged; the machine that it is from has to send it again"
    )]
    DamagedFile,

    #[error("the hub has had too many requests from this computer; try again in a minute")]
    TooManyRequests,

    #[error("the hub has an error of its own (HTTP {0}); try again later, or look at its log")]
    Unavailable(u16),

    #[error("the hub cannot be reached: {0}; check the network and whether the hub runs")]
    Unreachable(String),

    #[error(
        "the certificate of the hub is not valid ({0}); the hub needs one that browsers accept, \
         and the clock of this computer has to be right"
    )]
    Certificate(String),

    #[error("the hub did not answer in time; check the network and whether the hub runs")]
    TimedOut,

    /// A code that has no meaning of its own here.
    #[error(
        "the hub refused: {message} ({code}); check the address in the connection code, and \
         whether the hub is up to date; if this computer is no longer accepted, get a new \
         connection code and run `herdr-scrum hub connect CODE`"
    )]
    Refused { code: String, message: String },

    #[error(
        "what answers there is not a hub for herdr-scrum ({0}); check the address in the \
         connection code"
    )]
    NotAHub(String),

    /// Recorded when no request has a chance until the human has done something, see
    /// [`HubStop::Unusable`](crate::domain::HubStop::Unusable).
    #[error("{0}")]
    Unusable(String),
}

impl HubError {
    /// The error for an answer that is not `OK`.
    pub(super) fn from_code(code: &str, status: u16, message: &str, data: Option<&Value>) -> Self {
        let version = |name: &str| {
            let version = data.and_then(|data| data.get(name)).and_then(Value::as_u64);
            version.and_then(|version| u32::try_from(version).ok())
        };
        match code {
            "MACHINE_REVOKED" => Self::Revoked,
            "PROTOCOL_UNSUPPORTED" => Self::ProtocolUnsupported {
                min: version("min"),
                max: version("max"),
            },
            "NOT_FIRST_MACHINE" => Self::NotFirstMachine,
            "NOT_MAIN_MACHINE" => Self::NotMainMachine,
            "NOT_JOINED" => Self::NotJoined,
            "MACHINE_NAME_TAKEN" => Self::MachineNameTaken,
            "ALREADY_SHARED" => Self::AlreadyShared,
            "FILE_INCOMPLETE" => Self::FileIncomplete,
            "NOT_CURRENT_COPY" => Self::NotCurrentCopy,
            "FILE_MISMATCH" => Self::FileMismatch,
            "TOO_MANY_REQUESTS" => Self::TooManyRequests,
            _ if status >= 500 => Self::Unavailable(status),
            _ => Self::Refused {
                code: code.to_string(),
                message: message.to_string(),
            },
        }
    }

    /// Whether the same request may succeed a little later.
    pub fn is_temporary(&self) -> bool {
        match self {
            Self::FileGone
            | Self::NotCurrentCopy
            | Self::TooManyRequests
            | Self::Unavailable(_)
            | Self::Unreachable(_)
            | Self::TimedOut => true,
            Self::Revoked
            | Self::ProtocolUnsupported { .. }
            | Self::NotFirstMachine
            | Self::NotMainMachine
            | Self::NotJoined
            | Self::MachineNameTaken
            | Self::AlreadyShared
            | Self::FileIncomplete
            | Self::FileMismatch
            | Self::DamagedFile
            | Self::Certificate(_)
            | Self::Refused { .. }
            | Self::NotAHub(_)
            | Self::Unusable(_) => false,
        }
    }

    /// Whether something about the request itself is wrong.
    pub fn is_bad_request(&self) -> bool {
        matches!(self, Self::Refused { code, .. } if code == "BAD_REQUEST")
    }

    /// Set if no request at all has a chance until the human has done something.
    pub fn stop(&self) -> Option<HubStop> {
        match self {
            Self::Revoked => Some(HubStop::Revoked),
            Self::ProtocolUnsupported { .. } => Some(HubStop::Protocol(PROTOCOL)),
            // Other 4xx than a temporary one, a certificate that is not valid, and what answers
            // there is not a Hub for herdr-scrum: trying again changes nothing.
            Self::Refused { .. } | Self::NotAHub(_) | Self::Certificate(_) => {
                Some(HubStop::Unusable {
                    reason: self.to_string(),
                })
            }
            Self::Unusable(reason) => Some(HubStop::Unusable {
                reason: reason.clone(),
            }),
            _ => None,
        }
    }

    /// For programs that read `--json`.
    pub fn kind(&self) -> &'static str {
        match self {
            Self::Revoked => "revoked",
            Self::ProtocolUnsupported { .. } => "protocol_unsupported",
            Self::NotFirstMachine => "not_first_machine",
            Self::NotMainMachine => "not_main_machine",
            Self::NotJoined => "not_joined",
            Self::MachineNameTaken => "machine_name_taken",
            Self::AlreadyShared => "already_shared",
            Self::FileIncomplete => "file_incomplete",
            Self::NotCurrentCopy => "not_current_copy",
            Self::FileMismatch => "file_mismatch",
            Self::FileGone => "file_gone",
            Self::DamagedFile => "damaged_file",
            Self::TooManyRequests => "too_many_requests",
            Self::Unavailable(_) => "unavailable",
            Self::Unreachable(_) => "unreachable",
            Self::Certificate(_) => "certificate",
            Self::TimedOut => "timed_out",
            Self::Refused { .. } => "refused",
            Self::NotAHub(_) => "not_a_hub",
            Self::Unusable(_) => "unusable",
        }
    }
}

/// The error that a stop was recorded for, as far as that is still known.
impl From<HubStop> for HubError {
    fn from(stop: HubStop) -> Self {
        match stop {
            HubStop::Revoked => Self::Revoked,
            HubStop::Protocol(_) => Self::ProtocolUnsupported {
                min: None,
                max: None,
            },
            HubStop::Unusable { reason } => Self::Unusable(reason),
        }
    }
}

/// Which side is too old, and what to do then. The other computers may need the same.
fn protocol_advice(min: &Option<u32>, max: &Option<u32>) -> String {
    match (min, max) {
        (Some(min), _) if *min > PROTOCOL => format!(
            "this herdr-scrum is too old for the hub: it speaks version {PROTOCOL} of their \
             protocol, and the hub needs at least {min}; update herdr-scrum"
        ),
        (_, Some(max)) if *max < PROTOCOL => format!(
            "the hub is too old for this herdr-scrum: it speaks version {max} of their \
             protocol at most, and this is version {PROTOCOL}; update the hub, then run \
             `herdr-scrum hub status`"
        ),
        _ => format!(
            "the hub does not speak version {PROTOCOL} of the protocol; update herdr-scrum and \
             the hub, then run `herdr-scrum hub status`"
        ),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    /// Every code of the table in the protocol, and what is not in it.
    #[test]
    fn every_error_says_what_to_do_and_whether_to_try_again() {
        let from = |code, status| HubError::from_code(code, status, "no", None);
        for (error, says, is_temporary, stops) in [
            (
                from("MACHINE_REVOKED", 401),
                "hub connect CODE",
                false,
                true,
            ),
            (
                from("NOT_FIRST_MACHINE", 403),
                "run this command there",
                false,
                false,
            ),
            (from("NOT_MAIN_MACHINE", 403), "do it there", false, false),
            (from("NOT_JOINED", 403), "has not joined", false, false),
            (
                from("MACHINE_NAME_TAKEN", 409),
                "choose another name",
                false,
                false,
            ),
            (
                from("ALREADY_SHARED", 409),
                "for it there first",
                false,
                false,
            ),
            (from("FILE_INCOMPLETE", 412), "upload it", false, false),
            (from("NOT_CURRENT_COPY", 409), "a new one soon", true, false),
            (
                from("FILE_MISMATCH", 400),
                "check the network",
                false,
                false,
            ),
            (HubError::FileGone, "a newer one", true, false),
            (HubError::DamagedFile, "send it again", false, false),
            (from("TOO_MANY_REQUESTS", 429), "in a minute", true, false),
            (from("INTERNAL_SERVER_ERROR", 500), "HTTP 500", true, false),
            (from("SOMETHING", 503), "HTTP 503", true, false),
            (from("BAD_REQUEST", 400), "no (BAD_REQUEST)", false, true),
            (from("UNAUTHORIZED", 401), "no (UNAUTHORIZED)", false, true),
            (from("NOT_FOUND", 404), "no (NOT_FOUND)", false, true),
            (HubError::Unusable("stop".to_string()), "stop", false, true),
            (
                HubError::Unreachable("refused".to_string()),
                "check the network",
                true,
                false,
            ),
            (HubError::TimedOut, "check the network", true, false),
            (
                HubError::Certificate("expired".to_string()),
                "one that browsers accept",
                false,
                true,
            ),
            (
                HubError::NotAHub("HTTP 404".to_string()),
                "check the address",
                false,
                true,
            ),
        ] {
            assert!(error.to_string().contains(says), "{error}");
            assert_eq!(error.is_temporary(), is_temporary, "{error}");
            assert_eq!(error.stop().is_some(), stops, "{error}");
        }
    }

    #[test]
    fn the_older_side_is_the_one_to_update() {
        let unsupported = |data: Value| {
            let error = HubError::from_code("PROTOCOL_UNSUPPORTED", 400, "", Some(&data));
            assert_eq!(error.stop(), Some(HubStop::Protocol(PROTOCOL)));
            assert!(!error.is_temporary());
            error.to_string()
        };
        // As in the protocol, although a hub that speaks version 1 would not say it.
        let both = "update herdr-scrum and the hub";
        assert!(unsupported(json!({"min":1,"max":1})).contains(both));
        assert!(unsupported(json!(null)).contains(both));
        let here = unsupported(json!({"min": PROTOCOL + 1, "max": PROTOCOL + 2}));
        assert!(here.ends_with("; update herdr-scrum"), "{here}");
        let hub = unsupported(json!({"min": 0, "max": PROTOCOL - 1}));
        assert!(hub.contains("; update the hub, then"), "{hub}");
    }
}
