//! How far the Base Branches of Shared Boards are on each Machine: `hub follow`, and the part
//! of `hub status` about them.

use anyhow::{Context, bail};
use serde_json::{Value, json};

use crate::cli::HubFollowArgs;
use crate::config::Config;
use crate::domain::{JoinedBoard, SharedBoard};
use crate::service::base_branches::{
    BaseElsewhere, BaseHere, Followed, Place, PlaceState, base_elsewhere, base_here, follow,
};
use crate::service::follow::{FastForward, Reason};
use crate::store::Store;

/// Have the Base Branches here follow now. The step does this by itself, in a process of its
/// own.
pub(super) fn run(args: HubFollowArgs) -> anyhow::Result<()> {
    let mut store = Store::open_default_for_reading().context("open scrum database")?;
    let followed = follow(&mut store, args.board.as_deref())?;
    if followed.is_empty() {
        println!("this computer has not joined a board of another machine");
    }
    let mut has_failed = false;
    for Followed { board, result } in followed {
        let slug = &board.slug;
        match result {
            None => println!("{slug}: nothing new from {}", board.main_machine),
            Some((base, Ok(outcome))) => {
                let text = match outcome {
                    FastForward::Advanced(commits) => format!("got {}", count(commits)),
                    outcome => describe(&base.branch, &outcome),
                };
                println!("{slug}: {} {text}", base.branch);
            }
            Some((base, Err(error))) => {
                has_failed = true;
                eprintln!("{slug}: {} could not follow: {error:#}", base.branch);
            }
        }
    }
    if has_failed {
        bail!("not all branches could follow; this computer tries again every minute");
    }
    Ok(())
}

fn count(commits: usize) -> String {
    match commits {
        1 => "1 commit".to_string(),
        commits => format!("{commits} commits"),
    }
}

/// Where a branch here is, compared with what has arrived for it.
fn describe(branch: &str, outcome: &FastForward) -> String {
    match outcome {
        FastForward::Unchanged => "is up to date".to_string(),
        FastForward::Advanced(behind) => {
            format!("is {} behind and follows within a minute", count(*behind))
        }
        FastForward::Stayed { reason, behind: 0 } => match reason {
            Reason::OwnCommits(own) => {
                format!("is up to date, and has {} of its own", count(*own))
            }
            reason => format!("stays as it is: {reason}"),
        },
        FastForward::Stayed { reason, behind } => format!(
            "is {} behind and stays as it is: {reason}; what has arrived is at hub/{branch}",
            count(*behind)
        ),
    }
}

/// The lines of `hub status` about a Shared Board, one for each Machine that has joined it.
pub(super) fn lines_elsewhere(store: &Store, board: &SharedBoard, config: &Config) -> Vec<String> {
    let base = match base_elsewhere(store, board, config) {
        Ok(Some(base)) => base,
        Ok(None) => return Vec::new(),
        Err(error) => return vec![format!("WARNING no base branch to send: {error:#}")],
    };
    let BaseElsewhere {
        branch, machines, ..
    } = &base;
    let line = |(machine, place): &(String, Place)| {
        let text = match (place.state, place.has_arrived) {
            (PlaceState::UpToDate, _) => "up to date".to_string(),
            (PlaceState::Behind(behind), false) => format!("{} behind", count(behind)),
            (PlaceState::Behind(behind), true) => format!(
                "{} behind; what it lacks has arrived, but the branch stays as it is, and \
                 `herdr-scrum hub status` on {machine} says why",
                count(behind)
            ),
            (PlaceState::OwnCommits, false) => {
                "stays as it is, because it has commits of its own; not all from here have \
                 arrived yet"
                    .to_string()
            }
            (PlaceState::OwnCommits, true) => {
                "stays as it is, because it has commits of its own; all from here have arrived"
                    .to_string()
            }
            (PlaceState::Rewritten(behind), _) => {
                let lacks = match behind {
                    0 => String::new(),
                    behind => format!("; it is {} behind", count(behind)),
                };
                format!("stays as it is, because the history of {branch} was rewritten here{lacks}")
            }
        };
        format!("{branch} on {machine}: {text}")
    };
    machines.iter().map(line).collect()
}

/// The same for programs. `null` if nobody has joined the board.
pub(super) fn json_elsewhere(store: &Store, board: &SharedBoard, config: &Config) -> Value {
    let base = match base_elsewhere(store, board, config) {
        Ok(Some(base)) => base,
        Ok(None) => return Value::Null,
        Err(error) => {
            return json!({
                "branch": null,
                "commit": null,
                "machines": [],
                "problem": format!("{error:#}"),
            });
        }
    };
    let machine = |(machine, place): &(String, Place)| {
        let (state, behind) = match place.state {
            PlaceState::UpToDate => ("up_to_date", Some(0)),
            PlaceState::Behind(behind) => ("behind", Some(behind)),
            PlaceState::OwnCommits => ("own_commits", None),
            PlaceState::Rewritten(behind) => ("rewritten", Some(behind)),
        };
        json!({
            "machine": machine,
            "state": state,
            "behind": behind,
            "has_arrived": place.has_arrived,
        })
    };
    json!({
        "branch": base.branch,
        "commit": base.commit,
        "machines": base.machines.iter().map(machine).collect::<Vec<_>>(),
        "problem": null,
    })
}

/// The line of `hub status` about a board that this computer has joined.
pub(super) fn line_here(store: &Store, board: &JoinedBoard) -> Option<String> {
    let base = match base_here(store, board) {
        Ok(base) => base?,
        Err(error) => return Some(format!("WARNING the base branch: {error:#}")),
    };
    let BaseHere {
        branch,
        outcome,
        problem,
        ..
    } = &base;
    let text = match outcome {
        Some(outcome) => describe(branch, outcome),
        None => format!(
            "is behind; the commits of {} are not here yet",
            board.main_machine
        ),
    };
    // What has stopped it once says nothing about a branch that is there by now.
    let problem = problem.as_ref().filter(|_| {
        !matches!(
            outcome,
            Some(FastForward::Unchanged | FastForward::Stayed { .. })
        )
    });
    let problem = problem.map(|problem| format!("; the last attempt failed: {problem}"));
    Some(format!("{branch} {text}{}", problem.unwrap_or_default()))
}

/// The same for programs. `null` if nothing was heard about the branch yet.
pub(super) fn json_here(store: &Store, board: &JoinedBoard) -> Value {
    let base = match base_here(store, board) {
        Ok(Some(base)) => base,
        Ok(None) => return Value::Null,
        Err(error) => {
            return json!({
                "branch": null,
                "commit": null,
                "state": null,
                "behind": null,
                "reason": null,
                "problem": format!("{error:#}"),
            });
        }
    };
    let (state, behind, reason) = match &base.outcome {
        None => ("not_arrived", None, None),
        Some(FastForward::Unchanged) => ("up_to_date", Some(0), None),
        Some(FastForward::Advanced(behind)) => ("behind", Some(*behind), None),
        Some(FastForward::Stayed { reason, behind }) => {
            let state = match reason {
                Reason::OwnCommits(_) => "own_commits",
                Reason::Rewritten { .. } => "rewritten",
                _ => "behind",
            };
            (state, Some(*behind), Some(reason.to_string()))
        }
    };
    json!({
        "branch": base.branch,
        "commit": base.commit,
        "state": state,
        "behind": behind,
        "reason": reason,
        "problem": base.problem,
    })
}
