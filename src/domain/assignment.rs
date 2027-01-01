//! What an agent is started for, and how the human is told that it does not get
//! to it.

use super::Message;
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
    /// one sentence that the TUI translates. The first two values are the kind of the agent
    /// and the repository. The last two are what the board or the command line puts where
    /// the keys are: the keys that answer the agent and that start it again.
    pub const fn waiting(self) -> &'static str {
        match self {
            Self::Start => {
                "the Developer Agent {} is Waiting for Approval in {}; \
                 answer it ({} on the board), then start the item again ({})"
            }
            Self::Rework => {
                "the Developer Agent {} is Waiting for Approval in {}; \
                 answer it ({} on the board), then return the item again ({})"
            }
            Self::Review => {
                "the Reviewer {} is Waiting for Approval in {}; \
                 answer it ({} on the board), then start the review again ({})"
            }
            Self::Finalize => {
                "the Finalizer {} is Waiting for Approval in {}; \
                 answer it ({} on the board), then accept the item again ({})"
            }
        }
    }

    /// The same sentence on the command line, where there are no keys: the values are the
    /// agent, the repository and the key of the item twice, for the commands that answer
    /// the agent and that start it again.
    pub const fn waiting_commands(self) -> &'static str {
        match self {
            Self::Start => {
                "the Developer Agent {} is Waiting for Approval in {}; \
                 answer it (`item focus {}`), then start the item again (`item start {}`)"
            }
            Self::Rework => {
                "the Developer Agent {} is Waiting for Approval in {}; \
                 answer it (`item focus {}`), then return the item again \
                 (`item rework {} \"reason\"`)"
            }
            Self::Review => {
                "the Reviewer {} is Waiting for Approval in {}; \
                 answer it (`item focus {}`), then start the review again (`item review start {}`)"
            }
            Self::Finalize => {
                "the Finalizer {} is Waiting for Approval in {}; \
                 answer it (`item focus {}`), then accept the item again (`item move {} done`)"
            }
        }
    }

    /// The key that starts such an agent again when no other is bound. The history keeps
    /// these default keys in its notes; the board names the keys of `[keys]` when it shows
    /// them, and the command line names the commands.
    pub fn key(self) -> &'static str {
        match self {
            Self::Start => "s",
            Self::Rework => "w",
            Self::Review => "v",
            Self::Finalize => "d",
        }
    }

    /// The key that answers a waiting agent when no other is bound.
    pub const fn answer_key() -> &'static str {
        "f"
    }

    /// The waiting sentence with `answer` and `again` where the keys or commands stand.
    pub fn waiting_message(self, agent: &str, repo: &str, answer: &str, again: &str) -> Message {
        Message::new(
            self.waiting(),
            [
                agent.to_string(),
                repo.to_string(),
                answer.to_string(),
                again.to_string(),
            ],
        )
    }

    /// The same with the commands of the command line.
    pub fn command_message(self, agent: &str, repo: &str, key: &str) -> String {
        let values = [
            agent.to_string(),
            repo.to_string(),
            key.to_string(),
            key.to_string(),
        ];
        Message::new(self.waiting_commands(), values).to_string()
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
        Assignment::ALL
            .into_iter()
            .find_map(|assignment| Self::parse_with(assignment, note))
    }

    fn parse_with(assignment: Assignment, note: &str) -> Option<Self> {
        let mut values = values_in(assignment.waiting(), note)?.into_iter();
        Some(Self {
            assignment,
            agent: values.next()?,
            repo: values.next()?,
        })
    }

    /// The waiting sentence that ends `text`, and what stands before it.
    pub fn ending(text: &str) -> Option<(String, Self)> {
        for assignment in Assignment::ALL {
            let prefix = assignment.waiting().split("{}").next()?;
            for (at, _) in text.match_indices(prefix) {
                if let Some(waiting) = Self::parse_with(assignment, &text[at..]) {
                    return Some((text[..at].to_string(), waiting));
                }
            }
        }
        None
    }

    /// The sentence as the history stores it, with the default keys. Older versions wrote
    /// the same text, and the board replaces the keys when it shows it.
    pub fn note_text(&self) -> String {
        let answer = format!("`{}`", Assignment::answer_key());
        let again = format!("`{}`", self.assignment.key());
        self.assignment
            .waiting_message(&self.agent, &self.repo, &answer, &again)
            .to_string()
    }

    /// The same sentence for the command line, where there are no keys: the commands that
    /// answer the agent and that start it again.
    pub fn command_text(&self, key: &str) -> String {
        self.assignment
            .command_message(&self.agent, &self.repo, key)
    }

    /// `text` with a waiting sentence at its end written with the commands of `key`.
    pub fn commands_in(text: &str, key: &str) -> String {
        match Self::ending(text) {
            Some((before, waiting)) => format!("{before}{}", waiting.command_text(key)),
            None => text.to_string(),
        }
    }

    /// The repository without the directories that lead to it.
    pub fn repo_name(&self) -> &str {
        self.repo.rsplit('/').next().unwrap_or(&self.repo)
    }
}

impl std::fmt::Display for Waiting {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(&self.note_text())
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

    #[test]
    fn a_note_stored_before_the_keys_could_change_still_reads_the_same() {
        for (assignment, old) in [
            (
                Assignment::Start,
                "the Developer Agent codex is Waiting for Approval in ~/demo; \
                 answer it (`f` on the board), then start the item again (`s`)",
            ),
            (
                Assignment::Rework,
                "the Developer Agent codex is Waiting for Approval in ~/demo; \
                 answer it (`f` on the board), then return the item again (`w`)",
            ),
            (
                Assignment::Review,
                "the Reviewer codex is Waiting for Approval in ~/demo; \
                 answer it (`f` on the board), then start the review again (`v`)",
            ),
            (
                Assignment::Finalize,
                "the Finalizer codex is Waiting for Approval in ~/demo; \
                 answer it (`f` on the board), then accept the item again (`d`)",
            ),
        ] {
            let waiting = Waiting::parse(old).expect("an old note");
            assert_eq!(waiting.assignment, assignment);
            assert_eq!(waiting.agent, "codex");
            assert_eq!(waiting.repo, "~/demo");
            assert_eq!(waiting.note_text(), old);
        }
    }

    #[test]
    fn a_waiting_sentence_can_name_commands_instead_of_keys() {
        let waiting = Waiting {
            assignment: Assignment::Review,
            agent: "codex".to_string(),
            repo: "~/demo".to_string(),
        };
        assert_eq!(
            waiting.command_text("S-1"),
            "the Reviewer codex is Waiting for Approval in ~/demo; \
             answer it (`item focus S-1`), then start the review again (`item review start S-1`)"
        );
        let preceded = format!("S-1 needs you: {}", waiting.note_text());
        assert_eq!(
            Waiting::commands_in(&preceded, "S-1"),
            format!("S-1 needs you: {}", waiting.command_text("S-1"))
        );
        for (assignment, again) in [
            (Assignment::Start, "`item start S-1`"),
            (Assignment::Rework, "`item rework S-1 \"reason\"`"),
            (Assignment::Review, "`item review start S-1`"),
            (Assignment::Finalize, "`item move S-1 done`"),
        ] {
            let waiting = Waiting {
                assignment,
                agent: "codex".to_string(),
                repo: "~/demo".to_string(),
            };
            let said = waiting.command_text("S-1");
            assert!(said.contains("`item focus S-1`"), "{said}");
            assert!(said.contains(again), "{said}");
            assert!(!said.contains("on the board"), "{said}");
            assert!(!said.contains("(`f`"), "{said}");
        }
    }
}
