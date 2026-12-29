//! Telling the Main Machine which commits are here, so that it only sends what is missing.

use std::collections::HashSet;
use std::path::Path;
use std::process::Command;

use anyhow::{Context, bail};
use serde_json::json;

use super::send;
use crate::config::Config;
use crate::domain::{MESSAGE_FORMAT, NewMessage};
use crate::process;
use crate::service::bundle::Destination;
use crate::service::finalize::rev_parse;
use crate::service::worktree::configured_or_current_branch;
use crate::store::Store;

pub(super) const HAS: &str = "has";

/// How far the oldest commit that is told may be behind the newest one.
const FURTHEST: usize = 4096;

/// Tell the Machine `main_machine` which commits the Base Branch has here, in the clone `repo`
/// for the board `slug`. The Hub knows that board as `hub_board_id`.
///
/// This has to happen when this computer joins the board, and whenever new commits have
/// arrived. It only writes the message: nobody waits for the Hub.
#[cfg_attr(
    not(test),
    expect(
        dead_code,
        reason = "S-110 is the item that lets a Machine join a board"
    )
)]
pub fn tell_commits(
    store: &mut Store,
    config: &Config,
    hub_board_id: &str,
    main_machine: &str,
    slug: &str,
    repo: &Path,
) -> anyhow::Result<()> {
    let base = configured_or_current_branch(repo, config.base_branch_for(slug).as_deref())?;
    let message = NewMessage {
        board: hub_board_id,
        to: main_machine,
        kind: HAS,
        payload: json!({
            "format": MESSAGE_FORMAT,
            "commits": commits(repo, &base)?,
            "dispatch": null,
        }),
        file: None,
    };
    send(store, &message)?;
    Ok(())
}

/// Commits that are here: first the one that the branch is at, then the one that was last
/// received for it, and then older ones of the branch, further and further apart.
///
/// The human may have commits on the branch that the Main Machine does not know. Then it
/// builds on the newest of the others that it does.
fn commits(repo: &Path, branch: &str) -> anyhow::Result<Vec<String>> {
    let count = format!("--max-count={}", FURTHEST + 1);
    let output = process::output(Command::new("git").arg("-C").arg(repo).args([
        "rev-list",
        "--first-parent",
        &count,
        &format!("refs/heads/{branch}"),
        "--",
    ]))
    .context("run git")?;
    if !output.status.success() {
        let error = String::from_utf8_lossy(&output.stderr);
        bail!("look for the commits of {branch}: {}", error.trim());
    }
    let history = String::from_utf8_lossy(&output.stdout);
    let history: Vec<&str> = history.lines().collect();
    let distances = std::iter::successors(Some(1), |distance| Some(distance * 2));
    let distances = distances.take_while(|distance| *distance <= FURTHEST);

    let mut commits: Vec<String> = history
        .first()
        .map(|it| it.to_string())
        .into_iter()
        .collect();
    commits.extend(rev_parse(repo, &Destination::Branch(branch).reference()));
    commits.extend(distances.filter_map(|distance| history.get(distance).map(|it| it.to_string())));
    let mut seen = HashSet::new();
    commits.retain(|commit| seen.insert(commit.clone()));
    Ok(commits)
}
