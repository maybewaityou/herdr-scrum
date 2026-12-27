//! Definition of Done: running `check` commands and building the per-item
//! status shown by `item show` and the TUI.

use std::path::{Path, PathBuf};
use std::time::Duration;

use super::shell;
use crate::config::{DodConfig, WorkspaceMode};
use crate::domain::{Board, DodCheckResult, DodItem, DodStatus, Item};
use crate::store::Store;

/// Definition of Done state for one item: configured entries merged with the
/// current review round's verdicts and the latest check run.
pub fn dod_status(store: &Store, dod: &DodConfig, item: &Item) -> anyhow::Result<DodStatus> {
    if dod.is_empty() {
        return Ok(DodStatus::default());
    }
    let verdicts = store
        .current_review(item.id)?
        .map(|review| review.dod)
        .unwrap_or_default();
    let checks = store.latest_dod_check(item.id)?;
    Ok(DodStatus::build(
        &dod.items,
        dod.enforce,
        &verdicts,
        checks
            .as_ref()
            .map(|(at, results)| (at.as_str(), results.as_slice())),
    ))
}

/// Where an item's checks run: its linked worktree in `worktree` mode, else
/// the board's repository.
pub fn check_dir(board: &Board, item: &Item, mode: WorkspaceMode) -> Option<PathBuf> {
    let repo = PathBuf::from(board.repo_root.as_deref()?);
    if !repo.is_dir() {
        return None;
    }
    if mode == WorkspaceMode::Worktree
        && let Some(path) = super::worktree::item_worktree_path(board, item)
        && path.is_dir()
    {
        return Some(path);
    }
    Some(repo)
}

/// Run every entry that has a `check`, sequentially, in `cwd`.
pub fn run_checks(items: &[DodItem], cwd: &Path, timeout: Duration) -> Vec<DodCheckResult> {
    items
        .iter()
        .filter_map(|item| {
            let command = item.check()?;
            Some(run_check(&item.text, command, cwd, timeout))
        })
        .collect()
}

fn run_check(text: &str, command: &str, cwd: &Path, timeout: Duration) -> DodCheckResult {
    let (status, output) = match shell::run(command, cwd, timeout) {
        Ok(run) if run.status.is_none() => (
            None,
            format!("timed out after {}s\n{}", timeout.as_secs(), run.output),
        ),
        Ok(run) => (run.status, run.output),
        Err(error) => (None, format!("could not run check: {error}")),
    };
    DodCheckResult {
        text: text.to_string(),
        command: command.to_string(),
        passed: status.is_some_and(|status| status.success()),
        exit_code: status.and_then(|status| status.code()),
        output,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn item(text: &str, check: Option<&str>) -> DodItem {
        DodItem {
            text: text.to_string(),
            check: check.map(str::to_string),
        }
    }

    #[test]
    fn runs_checks_and_reports_failures() {
        let dir = tempfile::tempdir().expect("tempdir");
        std::fs::write(dir.path().join("marker"), "x").expect("write");
        let results = run_checks(
            &[
                item("marker exists", Some("test -f marker")),
                item("manual", None),
                item("fails", Some("echo boom >&2; exit 3")),
            ],
            dir.path(),
            Duration::from_secs(10),
        );
        assert_eq!(results.len(), 2);
        assert!(results[0].passed);
        assert!(!results[1].passed);
        assert_eq!(results[1].exit_code, Some(3));
        assert!(results[1].output.contains("boom"));
    }

    #[test]
    fn a_slow_check_times_out() {
        let dir = tempfile::tempdir().expect("tempdir");
        let started = std::time::Instant::now();
        let results = run_checks(
            // The shell waits for `sleep` here instead of becoming it.
            &[item("slow", Some("echo begun; sleep 30; true"))],
            dir.path(),
            Duration::from_secs(1),
        );
        assert!(!results[0].passed);
        assert_eq!(results[0].exit_code, None);
        assert_eq!(results[0].output, "timed out after 1s\nbegun");
        assert!(started.elapsed() < Duration::from_secs(10));
    }
}
