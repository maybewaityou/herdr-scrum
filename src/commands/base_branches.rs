//! How far the Base Branches of Shared Boards are on each Machine: `hub follow`, and the part
//! of `hub status` about them.

use anyhow::{Context, bail};
use jiff::Timestamp;
use serde_json::{Value, json};

use super::watch::ago;
use crate::cli::HubFollowArgs;
use crate::config::Config;
use crate::domain::{JoinedBoard, SharedBoard};
use crate::service::base_branches::{
    BaseElsewhere, BaseHere, Busy, Followed, Place, PlaceState, base_elsewhere, base_here, follow,
    not_followed_report, not_followed_text, one_line_reason,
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
    for Followed {
        board,
        result,
        busy,
    } in followed
    {
        let slug = &board.slug;
        match (result, busy) {
            (None, Some(busy)) if busy.is_stuck() => {
                has_failed = true;
                eprintln!("{slug}: {}", stuck_text(&busy));
            }
            (None, Some(busy)) => println!("{slug}: {}", busy_text(&busy)),
            (None, None) => println!("{slug}: nothing new from {}", board.main_machine),
            (Some((base, Ok(outcome))), _) => {
                let text = match outcome {
                    FastForward::Advanced(commits) => format!("got {}", count(commits)),
                    outcome => describe(&base.branch, &outcome),
                };
                println!("{slug}: {} {text}", base.branch);
            }
            (Some((base, Err(error))), _) => {
                has_failed = true;
                eprintln!(
                    "{slug}: {} could not follow: {}",
                    base.branch,
                    one_line_reason(&format!("{error:#}"))
                );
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

fn busy_text(busy: &Busy) -> String {
    let lasted = ago(Timestamp::now().duration_since(busy.since));
    format!("process {} has been at it for {lasted}", busy.process)
}

/// What the human should know of a process that keeps the branch from following.
fn stuck_text(busy: &Busy) -> String {
    format!(
        "{}, and the branch does not follow until it ends; it may be waiting for a merge in this \
         repository, and if it is stuck, `kill {}` ends it",
        busy_text(busy),
        busy.process
    )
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
            reason => format!("stays as it is: {}", one_line_reason(&reason.to_string())),
        },
        FastForward::Stayed { reason, behind } => format!(
            "is {} behind and stays as it is: {}; what has arrived is at hub/{branch}",
            count(*behind),
            one_line_reason(&reason.to_string())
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
        if let Some(report) = not_followed_report(place, machine, branch) {
            return report.to_string();
        }
        if let Some(problem) = &place.problem {
            return format!("{branch} on {machine}: WARNING {problem}");
        }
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
        let state = match place.state {
            PlaceState::UpToDate => "up_to_date",
            PlaceState::Behind(_) => "behind",
            PlaceState::OwnCommits => "own_commits",
            PlaceState::Rewritten(_) => "rewritten",
        };
        let not_followed = place.not_followed.as_ref().map(|it| {
            let text = not_followed_text(it, machine);
            let branch = if it.branch.is_empty() {
                &base.branch
            } else {
                &it.branch
            };
            json!({
                "branch": branch,
                "code": it.code,
                "reason": one_line_reason(&it.reason),
                "advice": text.advice.to_string(),
            })
        });
        let mut json = json!({
            "machine": machine,
            "state": state,
            "behind": place.behind,
            "has_arrived": place.has_arrived,
            "not_followed": not_followed,
        });
        if let Some(problem) = &place.problem {
            json["problem"] = json!(problem);
        }
        json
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
        Err(error) => {
            return Some(format!(
                "WARNING the base branch: {}",
                one_line_reason(&format!("{error:#}"))
            ));
        }
    };
    let BaseHere {
        branch,
        outcome,
        problem,
        stuck,
        ..
    } = &base;
    let text = match outcome {
        Some(FastForward::Advanced(behind)) if stuck.is_some() => {
            format!("is {} behind", count(*behind))
        }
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
    let problem = match stuck {
        Some(busy) => Some(format!("; {}", stuck_text(busy))),
        None => problem.map(|problem| format!("; the last attempt failed: {problem}")),
    };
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
                "problem": one_line_reason(&format!("{error:#}")),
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
            (
                state,
                Some(*behind),
                Some(one_line_reason(&reason.to_string())),
            )
        }
    };
    json!({
        "branch": base.branch,
        "commit": base.commit,
        "state": state,
        "behind": behind,
        "reason": reason,
        "problem": base.stuck.as_ref().map(stuck_text).or(base.problem),
    })
}

#[cfg(test)]
mod tests {
    use std::path::PathBuf;

    use super::*;

    fn untracked(name: &str) -> Reason {
        Reason::UntrackedFiles {
            checkout: PathBuf::from("/repo"),
            files: vec![PathBuf::from(name)],
        }
    }

    #[test]
    fn a_reason_with_a_line_break_is_written_on_one_line() {
        let reason = untracked("one\ntwo  three");
        let behind = FastForward::Stayed {
            reason: reason.clone(),
            behind: 2,
        };
        assert_eq!(
            describe("main", &behind),
            "is 2 commits behind and stays as it is: untracked files in /repo would be \
             overwritten: one two  three; what has arrived is at hub/main"
        );
        let not_behind = FastForward::Stayed { reason, behind: 0 };
        assert_eq!(
            describe("main", &not_behind),
            "stays as it is: untracked files in /repo would be overwritten: one two  three"
        );
    }

    #[test]
    fn a_reason_without_a_line_break_is_written_as_before() {
        let reason = untracked("one  two");
        let outcome = FastForward::Stayed { reason, behind: 0 };
        assert_eq!(
            describe("main", &outcome),
            "stays as it is: untracked files in /repo would be overwritten: one  two"
        );
    }
}
