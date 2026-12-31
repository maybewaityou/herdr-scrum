//! Telling the Main Machine which commits are here, so that it only sends what is missing.

use std::collections::HashSet;
use std::path::Path;
use std::process::Command;

use anyhow::{Context, bail};
use serde_json::json;

use super::send;
use crate::config::Config;
use crate::domain::{MESSAGE_FORMAT, NewMessage, NotFollowed};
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
/// This has to happen when this computer joins the board. After that,
/// [`crate::service::base_branches`] does it. It only writes the message: nobody waits for the
/// Hub.
pub fn tell_commits(
    store: &mut Store,
    config: &Config,
    hub_board_id: &str,
    main_machine: &str,
    slug: &str,
    repo: &Path,
) -> anyhow::Result<()> {
    let base = configured_or_current_branch(repo, config.base_branch_for(slug).as_deref())?;
    tell(store, hub_board_id, main_machine, &commits_of(repo, &base)?)
}

/// Tell the Machine `main_machine` that these commits are here, see [`commits_of`].
pub fn tell(
    store: &mut Store,
    hub_board_id: &str,
    main_machine: &str,
    commits: &[String],
) -> anyhow::Result<()> {
    tell_with(store, hub_board_id, main_machine, commits, None)
}

/// The same, and why the Base Branch did not follow, if it did not.
pub fn tell_with(
    store: &mut Store,
    hub_board_id: &str,
    main_machine: &str,
    commits: &[String],
    not_followed: Option<&NotFollowed>,
) -> anyhow::Result<()> {
    send(
        store,
        &has((hub_board_id, main_machine), commits, None, not_followed),
    )?;
    Ok(())
}

/// What is said to a Main Machine about the `commits` that are here. `dispatch` is the one whose
/// Bundle builds on others, and `not_followed` why the Base Branch did not follow, if it did not.
/// Every `has` says it again, because the Main Machine only keeps the newest one.
pub fn has<'a>(
    (hub_board_id, main_machine): (&'a str, &'a str),
    commits: &[String],
    dispatch: Option<&str>,
    not_followed: Option<&NotFollowed>,
) -> NewMessage<'a> {
    let mut payload = json!({
        "format": MESSAGE_FORMAT,
        "commits": commits,
        "dispatch": dispatch,
    });
    if let Some(not_followed) = not_followed {
        payload["not_followed"] = json!(not_followed);
    }
    NewMessage {
        board: hub_board_id,
        to: main_machine,
        kind: HAS,
        payload,
        file: None,
    }
}

/// Commits that are here: first the one that the branch is at, then the one that was last
/// received for it, and then older ones of the branch, further and further apart.
///
/// The human may have commits on the branch that the Main Machine does not know. Then it
/// builds on the newest of the others that it does.
///
/// Without such a branch, it begins with what was received for it, or else with whatever is
/// checked out: that also tells what need not be sent.
pub fn commits_of(repo: &Path, branch: &str) -> anyhow::Result<Vec<String>> {
    let arrived = Destination::Branch(branch).reference();
    let own = format!("refs/heads/{branch}");
    let start = [&own, &arrived]
        .into_iter()
        .find(|reference| rev_parse(repo, reference).is_some());
    let start = start.map_or("HEAD", String::as_str);
    let count = format!("--max-count={}", FURTHEST + 1);
    let output = process::output(Command::new("git").arg("-C").arg(repo).args([
        "rev-list",
        "--first-parent",
        &count,
        start,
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
    commits.extend(rev_parse(repo, &arrived));
    commits.extend(distances.filter_map(|distance| history.get(distance).map(|it| it.to_string())));
    let mut seen = HashSet::new();
    commits.retain(|commit| seen.insert(commit.clone()));
    Ok(commits)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_has_says_why_the_branch_did_not_follow_only_when_it_did_not() {
        let commits = vec!["a".to_string()];
        let without = has(("b_1", "m_mac"), &commits, None, None);
        assert!(
            without.payload.get("not_followed").is_none(),
            "{:?}",
            without.payload
        );
        let reason = NotFollowed {
            branch: "main".to_string(),
            code: "own_commits".to_string(),
            reason: "one commit of its own".to_string(),
        };
        let with = has(("b_1", "m_mac"), &commits, Some("d-1"), Some(&reason));
        assert_eq!(
            with.payload["not_followed"],
            json!({
                "branch": "main",
                "code": "own_commits",
                "reason": "one commit of its own",
            })
        );
        assert_eq!(with.payload["dispatch"], "d-1");
    }
}
