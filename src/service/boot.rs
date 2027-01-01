//! Bringing an agent from its start to its brief, whatever it is to do.
//!
//! An agent can have a question of its own before it takes any work, such as
//! whether it may trust the repository. Only the human answers that. The brief must
//! not end up there: the Enter after it would pick an answer.
//!
//! The pane of such an agent stays open for the human, with a token that names the
//! item. The next start of an agent for the item closes it.

use std::path::Path;
use std::time::Duration;

use anyhow::anyhow;

use super::start::{StartTarget, close_start_target};
use crate::config;
use crate::domain::{AgentStatus, Assignment, Board, Item, Waiting};
use crate::herdr::{Agent, Herdr, HerdrError};

/// Pane token that holds the [`mark`] of the item whose agent waits there.
const WAITING_TOKEN: &str = "scrum_waiting";

/// How long an agent that Herdr takes for ready may still come up with a question.
///
/// Herdr goes by what is on the screen some seconds after the start. An agent on a
/// busy machine shows an empty input line by then, and its question later.
const QUESTION_GRACE: Duration = Duration::from_secs(5);

/// An agent that is being started for an item.
pub(super) struct Boot<'a> {
    pub herdr: &'a Herdr,
    pub board: &'a Board,
    pub item: &'a Item,
    pub assignment: Assignment,
    pub kind: &'a str,
    pub args: &'a [String],
    pub name: &'a str,
    pub target: &'a StartTarget,
}

impl Boot<'_> {
    /// Start the agent and make sure that it can take its brief. Returns what the agent calls
    /// its session, if Herdr said it already.
    pub fn start(&self) -> anyhow::Result<Option<String>> {
        let pane = &self.target.pane_id;
        let agent = match self
            .herdr
            .agent_start(self.name, self.kind, pane, self.args)
        {
            Ok(agent) => agent,
            Err(error) if error.is_blocked_at_start() => return Err(self.waiting()),
            Err(error) => return Err(self.failed("did not start", &error)),
        };
        let session = super::herdr_runs::agent_session(&agent);
        match self.herdr.agent_blocks_within(self.name, QUESTION_GRACE) {
            Ok(false) => Ok(session),
            Ok(true) => Err(self.waiting()),
            Err(error) if error.is_blocked_at_start() => Err(self.waiting()),
            Err(error) => Err(self.failed("did not start", &error)),
        }
    }

    pub fn brief(&self, prompt: &str) -> anyhow::Result<()> {
        match self.herdr.agent_prompt(self.name, prompt) {
            Ok(_) => Ok(()),
            // Herdr has typed nothing then.
            Err(error) if error.is_agent_blocked() => Err(self.waiting()),
            Err(error) => Err(self.failed("did not get its brief", &error)),
        }
    }

    /// Close what was opened for an agent that does not get to its work, unless the
    /// human has to answer it there.
    pub fn give_up(&self, error: &anyhow::Error) {
        if !is_waiting(error) {
            close_start_target(self.herdr, self.target);
        }
    }

    fn waiting(&self) -> anyhow::Error {
        let mark = mark(self.board, self.item);
        // Best effort: without it the human has to find the tab, and to close it.
        let _ = self
            .herdr
            .pane_set_token(&self.target.pane_id, WAITING_TOKEN, &mark);
        let repo = self.board.repo_root.as_deref().unwrap_or(&self.board.slug);
        anyhow::Error::new(Waiting {
            assignment: self.assignment,
            agent: self.kind.to_string(),
            repo: below_home(repo, &config::home_dir()),
        })
    }

    /// Without the command, which holds the whole brief and with it the token of a
    /// Reviewer or Finalizer.
    fn failed(&self, what: &str, error: &HerdrError) -> anyhow::Error {
        let (kind, name) = (self.kind, self.name);
        anyhow!("{kind} agent {name} {what}: {}", error.reason())
    }
}

/// Whether an agent did not get to its work because it waits for the human.
pub(super) fn is_waiting(error: &anyhow::Error) -> bool {
    error.is::<Waiting>()
}

/// The agent of `item` that waits for the human before it takes its brief, if one
/// still does.
pub(super) fn waiting_agent(herdr: &Herdr, board: &Board, item: &Item) -> Option<Agent> {
    let mark = mark(board, item);
    let agents = herdr.agents().ok()?.agents;
    agents.into_iter().find(|agent| {
        agent.tokens.get(WAITING_TOKEN) == Some(&mark) && agent.status() == AgentStatus::Blocked
    })
}

/// Close the panes in which earlier agents of `item` have waited for the human. They
/// never got a brief, and another agent takes their place.
pub(super) fn close_waiting(herdr: &Herdr, board: &Board, item: &Item) {
    let mark = mark(board, item);
    let Ok(list) = herdr.panes() else {
        return;
    };
    for pane in list.panes {
        // The human may have given it the work by hand.
        let status = AgentStatus::from_field(pane.agent_status.as_deref());
        let is_used =
            item.pane_id.as_ref() == Some(&pane.pane_id) || status == AgentStatus::Working;
        if pane.tokens.get(WAITING_TOKEN) == Some(&mark) && !is_used {
            let _ = herdr.pane_close(&pane.pane_id);
        }
    }
}

fn mark(board: &Board, item: &Item) -> String {
    format!("{}/{}", board.slug, item.key)
}

/// `path` as a shell abbreviates it. A notification has little room.
pub(super) fn below_home(path: &str, home: &Path) -> String {
    match Path::new(path).strip_prefix(home) {
        Ok(rest) if !rest.as_os_str().is_empty() => format!("~/{}", rest.display()),
        _ => path.to_string(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_what_is_below_the_home_directory_is_abbreviated() {
        let home = Path::new("/home/me");
        assert_eq!(below_home("/home/me/work/demo", home), "~/work/demo");
        assert_eq!(below_home("/home/me", home), "/home/me");
        assert_eq!(below_home("/home/melanie/demo", home), "/home/melanie/demo");
    }
}
