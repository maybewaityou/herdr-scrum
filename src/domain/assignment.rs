//! What an agent is started for, and how the human is told that it does not get
//! to it.

use super::auto_review::values_in;

/// The work that an agent is started for.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Assignment {
    /// A Developer Agent begins with an item.
    Start,
    /// A Developer Agent addresses the reasons for a Rework.
    Rework,
    Review,
    Finalize,
}

impl Assignment {
    pub const ALL: [Self; 4] = [Self::Start, Self::Rework, Self::Review, Self::Finalize];

    /// Says that the agent has a question of its own before it takes any work, in
    /// one sentence that the TUI translates. The values are the kind of the agent
    /// and the repository.
    pub const fn waiting(self) -> &'static str {
        match self {
            Self::Start => {
                "the Developer Agent {} is Waiting for Approval in {}; \
                 answer it (`f` on the board), then start the item again (`s`)"
            }
            Self::Rework => {
                "the Developer Agent {} is Waiting for Approval in {}; \
                 answer it (`f` on the board), then return the item again (`w`)"
            }
            Self::Review => {
                "the Reviewer {} is Waiting for Approval in {}; \
                 answer it (`f` on the board), then start the review again (`v`)"
            }
            Self::Finalize => {
                "the Finalizer {} is Waiting for Approval in {}; \
                 answer it (`f` on the board), then accept the item again (`d`)"
            }
        }
    }

    /// The key that starts such an agent again.
    pub fn key(self) -> &'static str {
        match self {
            Self::Start => "s",
            Self::Rework => "w",
            Self::Review => "v",
            Self::Finalize => "d",
        }
    }
}

/// An agent that waits for the human instead of doing its work.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Waiting {
    pub assignment: Assignment,
    /// Such as `codex`.
    pub agent: String,
    pub repo: String,
}

impl Waiting {
    /// What `note` says, if it was written by [`Self::fmt`].
    pub fn parse(note: &str) -> Option<Self> {
        Assignment::ALL.into_iter().find_map(|assignment| {
            let mut values = values_in(assignment.waiting(), note)?.into_iter();
            Some(Self {
                assignment,
                agent: values.next()?,
                repo: values.next()?,
            })
        })
    }

    /// The repository without the directories that lead to it.
    pub fn repo_name(&self) -> &str {
        self.repo.rsplit('/').next().unwrap_or(&self.repo)
    }
}

impl std::fmt::Display for Waiting {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        let text = self.assignment.waiting().replacen("{}", &self.agent, 1);
        f.write_str(&text.replacen("{}", &self.repo, 1))
    }
}

/// The agent has asked something before it got its brief.
impl std::error::Error for Waiting {}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_waiting_agent_can_be_read_from_the_note_about_it() {
        for assignment in Assignment::ALL {
            let waiting = Waiting {
                assignment,
                agent: "codex".to_string(),
                repo: "~/work/my repo".to_string(),
            };
            let note = waiting.to_string();
            assert!(!note.contains("{}"), "{note}");
            assert!(
                note.contains(&format!("(`{}`)", assignment.key())),
                "{note}"
            );
            assert_eq!(Waiting::parse(&note), Some(waiting.clone()));
            assert_eq!(waiting.repo_name(), "my repo");
        }
        assert_eq!(Waiting::parse("agent_failed: agent did not boot"), None);
    }
}
