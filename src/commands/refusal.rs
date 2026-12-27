//! What to do on the command line about something that was refused.

use crate::service::{NotStartable, Refusal};

/// Add the way out to a [`Refusal`]. Other errors stay as they are.
pub fn with_advice(error: anyhow::Error) -> anyhow::Error {
    match explained(&error) {
        Some(text) => anyhow::Error::msg(text),
        None => error,
    }
}

fn explained(error: &anyhow::Error) -> Option<String> {
    if let Some(NotStartable(problems)) = error.downcast_ref() {
        let lines = problems
            .iter()
            .map(|problem| explained(problem).unwrap_or_else(|| problem.to_string()));
        return Some(lines.collect::<Vec<_>>().join("\n"));
    }
    let refusal: &Refusal = error.downcast_ref()?;
    let advice = match refusal {
        Refusal::OpenDependencies { .. } => "; finish those first or pass --force".to_string(),
        Refusal::NotReady { key, .. } => {
            format!("\nrefine it first (for example `item refine {key}`), or pass --force")
        }
        Refusal::DodUnmet { .. } => {
            "\nfix the failing entries, or pass --force to accept anyway (recorded)".to_string()
        }
        Refusal::ChecksRunning { .. } => "; wait for them or stop them there, \
             or pass --force to accept without them (recorded)"
            .to_string(),
        Refusal::BulkDone => "; move Review items one at a time, \
             or pass --force to skip the merge/cleanup gate"
            .to_string(),
        Refusal::InAnotherSession { .. } => "; run this command there".to_string(),
    };
    Some(format!("{refusal}{advice}"))
}
