//! What the events of an item keep in `item_event.payload_json`.

use std::collections::BTreeMap;

use serde::{Deserialize, Serialize};

use super::{AgentRole, DodCheckResult, EditedField, EventKind, ExtraChanges, ReworkKind};

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct ScopePayload {
    pub sprint_id: i64,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct ReworkPayload {
    #[serde(skip_serializing_if = "Option::is_none")]
    pub kind: Option<ReworkKind>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub agent_kind: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub commit: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct EditPayload {
    pub before: BTreeMap<EditedField, Option<String>>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct AgentLinkPayload {
    #[serde(default)]
    pub herdr_socket: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub agent_kind: Option<String>,
    /// What the agent calls its session, as Herdr said it when the link was made.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub agent_session: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct AgentSyncPayload {
    pub agent_status: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub machine: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct WaitPayload {
    pub agent_status: String,
    pub role: AgentRole,
    pub from: String,
    pub to: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub machine: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct CompletionPayload {
    pub message: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub settled: Option<i64>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct PromptedPayload {
    pub message: String,
    pub machine: String,
    pub text: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct PromptNotDeliveredPayload {
    pub message: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct ReviewRequestedPayload {
    pub agent_kind: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct MachinePayload {
    pub machine: String,
}

/// Every kind of content of `item_event.payload_json`, with the event kinds that carry it.
macro_rules! event_payloads {
    ($($variant:ident($ty:ty) : [$($kind:ident),+]),+ $(,)?) => {
        #[derive(Debug, Clone, PartialEq, Eq)]
        pub enum EventPayload {
            $($variant($ty)),+
        }

        #[derive(Debug, Clone, Copy, PartialEq, Eq)]
        pub enum PayloadKind {
            $($variant),+
        }

        #[cfg(test)]
        pub const ALL_PAYLOAD_KINDS: &[PayloadKind] = &[$(PayloadKind::$variant),+];

        impl EventPayload {
            /// The kind of content, for [`PayloadKind`].
            pub fn kind(&self) -> PayloadKind {
                match self {
                    $(EventPayload::$variant(_) => PayloadKind::$variant),+
                }
            }

            /// The JSON that `item_event.payload_json` keeps for `event_kind`.
            ///
            /// Panics when `event_kind` is not one of the event kinds that carry this content.
            pub fn to_json_for(&self, event_kind: EventKind) -> String {
                assert!(
                    self.kind().event_kinds().contains(&event_kind),
                    "{} does not keep {:?} in its payload",
                    event_kind,
                    self.kind()
                );
                let written = match self {
                    $(EventPayload::$variant(payload) => serde_json::to_string(payload)),+
                };
                written.expect("an event payload serializes")
            }
        }

        impl PayloadKind {
            /// The event kinds that carry this content.
            pub fn event_kinds(self) -> &'static [EventKind] {
                match self {
                    $(PayloadKind::$variant => &[$(EventKind::$kind),+]),+
                }
            }

            /// A sample with every field set to something other than the default.
            #[cfg(test)]
            pub fn sample(self) -> EventPayload {
                match self {
                    $(PayloadKind::$variant => EventPayload::$variant(<$ty as Sample>::sample())),+
                }
            }
        }

        /// A sample of every kind of content for each event kind that carries it.
        #[cfg(test)]
        pub fn samples() -> Vec<(EventKind, EventPayload)> {
            let mut samples = Vec::new();
            for &kind in ALL_PAYLOAD_KINDS {
                let payload = kind.sample();
                for &event_kind in kind.event_kinds() {
                    samples.push((event_kind, payload.clone()));
                }
            }
            samples
        }

        /// Every event kind that carries content in `item_event.payload_json`.
        #[cfg(test)]
        pub fn all_event_kinds() -> Vec<EventKind> {
            ALL_PAYLOAD_KINDS
                .iter()
                .flat_map(|kind| kind.event_kinds())
                .copied()
                .collect()
        }
    };
}

event_payloads!(
    Scope(ScopePayload) : [AddedToSprint, RemovedFromSprint],
    Rework(ReworkPayload) : [ReworkRequested, AutoReworkRequested],
    Edit(EditPayload) : [Edited],
    DodChecked(Vec<DodCheckResult>) : [DodChecked],
    AgentLink(AgentLinkPayload) : [Created, Started, Linked],
    AgentSync(AgentSyncPayload) : [AgentSync],
    Wait(WaitPayload) : [AgentWaiting, AgentWaitOver],
    Completion(CompletionPayload) : [CompletionReported],
    Prompted(PromptedPayload) : [Prompted],
    PromptNotDelivered(PromptNotDeliveredPayload) : [PromptNotDelivered],
    ReviewRequested(ReviewRequestedPayload) : [ReviewRequested],
    Machine(MachinePayload) : [Blocked],
    ExtraChanges(ExtraChanges) : [ExtraChanges],
);

#[cfg(test)]
pub trait Sample: Sized {
    fn sample() -> Self;
}

#[cfg(test)]
impl Sample for String {
    fn sample() -> Self {
        "sample".to_string()
    }
}

#[cfg(test)]
impl Sample for bool {
    fn sample() -> Self {
        true
    }
}

#[cfg(test)]
impl Sample for i32 {
    fn sample() -> Self {
        1
    }
}

#[cfg(test)]
impl Sample for i64 {
    fn sample() -> Self {
        1
    }
}

#[cfg(test)]
impl Sample for u32 {
    fn sample() -> Self {
        3
    }
}

#[cfg(test)]
impl Sample for usize {
    fn sample() -> Self {
        1
    }
}

#[cfg(test)]
impl<T: Sample> Sample for Option<T> {
    fn sample() -> Self {
        Some(T::sample())
    }
}

#[cfg(test)]
impl<T: Sample> Sample for Vec<T> {
    fn sample() -> Self {
        vec![T::sample()]
    }
}

#[cfg(test)]
impl Sample for AgentRole {
    fn sample() -> Self {
        AgentRole::Developer
    }
}

#[cfg(test)]
impl Sample for ReworkKind {
    fn sample() -> Self {
        ReworkKind::Review
    }
}

#[cfg(test)]
impl Sample for BTreeMap<EditedField, Option<String>> {
    fn sample() -> Self {
        EditedField::ALL
            .into_iter()
            .map(|field| (field, Some(format!("before {}", field.as_str()))))
            .collect()
    }
}

#[cfg(test)]
impl Sample for DodCheckResult {
    fn sample() -> Self {
        Self {
            text: String::sample(),
            command: String::sample(),
            passed: bool::sample(),
            exit_code: Option::<i32>::sample(),
            output: String::sample(),
            commit: Option::<String>::sample(),
            machine: Option::<String>::sample(),
        }
    }
}

#[cfg(test)]
macro_rules! sampled {
    ($name:ident { $($field:ident : $ty:ty),* $(,)? }) => {
        #[cfg(test)]
        impl Sample for $name {
            fn sample() -> Self {
                Self { $($field: <$ty as Sample>::sample()),* }
            }
        }
    };
}

#[cfg(test)]
sampled!(ScopePayload { sprint_id: i64 });
#[cfg(test)]
sampled!(ReworkPayload {
    kind: Option<ReworkKind>,
    agent_kind: Option<String>,
    commit: Option<String>,
});
#[cfg(test)]
sampled!(EditPayload {
    before: BTreeMap<EditedField, Option<String>>,
});
#[cfg(test)]
sampled!(AgentLinkPayload {
    herdr_socket: String,
    agent_kind: Option<String>,
    agent_session: Option<String>,
});
#[cfg(test)]
sampled!(AgentSyncPayload {
    agent_status: String,
    machine: Option<String>,
});
#[cfg(test)]
sampled!(WaitPayload {
    agent_status: String,
    role: AgentRole,
    from: String,
    to: String,
    machine: Option<String>,
});
#[cfg(test)]
sampled!(CompletionPayload {
    message: String,
    settled: Option<i64>,
});
#[cfg(test)]
sampled!(PromptedPayload {
    message: String,
    machine: String,
    text: String,
});
#[cfg(test)]
sampled!(PromptNotDeliveredPayload { message: String });
#[cfg(test)]
sampled!(ReviewRequestedPayload { agent_kind: String });
#[cfg(test)]
sampled!(MachinePayload { machine: String });
#[cfg(test)]
sampled!(ExtraChanges {
    commit: String,
    files: Vec<String>,
    more: usize,
    command: String,
});
