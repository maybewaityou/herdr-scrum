//! Definition of Done: running `check` commands and building the per-item
//! status shown by `item show` and the TUI.

use std::io::Read;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::time::{Duration, Instant};

use crate::config::{DodConfig, WorkspaceMode};
use crate::domain::{Board, DodCheckResult, DodItem, DodStatus, Item};
use crate::store::Store;

/// How much of a failing check's output is kept in the event payload.
const OUTPUT_TAIL_CHARS: usize = 2000;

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
    let failed = |output: String| DodCheckResult {
        text: text.to_string(),
        command: command.to_string(),
        passed: false,
        exit_code: None,
        output,
    };

    let mut child = match Command::new("sh")
        .arg("-c")
        .arg(command)
        .current_dir(cwd)
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
    {
        Ok(child) => child,
        Err(error) => return failed(format!("could not run check: {error}")),
    };

    // Drain both pipes on threads so a chatty check cannot fill a pipe buffer
    // and deadlock while we wait for it.
    let stdout = child.stdout.take().map(drain);
    let stderr = child.stderr.take().map(drain);

    let started = Instant::now();
    let status = loop {
        match child.try_wait() {
            Ok(Some(status)) => break Some(status),
            Ok(None) if started.elapsed() >= timeout => {
                let _ = child.kill();
                let _ = child.wait();
                break None;
            }
            Ok(None) => std::thread::sleep(Duration::from_millis(50)),
            Err(_) => break None,
        }
    };

    let mut output = String::new();
    for handle in [stdout, stderr].into_iter().flatten() {
        if let Ok(text) = handle.join() {
            output.push_str(&text);
        }
    }
    let output = tail(&output, OUTPUT_TAIL_CHARS);

    match status {
        Some(status) => DodCheckResult {
            text: text.to_string(),
            command: command.to_string(),
            passed: status.success(),
            exit_code: status.code(),
            output,
        },
        None => failed(format!("timed out after {}s\n{output}", timeout.as_secs())),
    }
}

fn drain<R: Read + Send + 'static>(mut reader: R) -> std::thread::JoinHandle<String> {
    std::thread::spawn(move || {
        let mut buffer = Vec::new();
        let _ = reader.read_to_end(&mut buffer);
        String::from_utf8_lossy(&buffer).into_owned()
    })
}

fn tail(text: &str, max_chars: usize) -> String {
    let count = text.chars().count();
    if count <= max_chars {
        return text.trim_end().to_string();
    }
    let skipped: String = text.chars().skip(count - max_chars).collect();
    format!("…{}", skipped.trim_end())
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
        let results = run_checks(
            &[item("slow", Some("sleep 5"))],
            dir.path(),
            Duration::from_millis(200),
        );
        assert!(!results[0].passed);
        assert!(results[0].output.contains("timed out"));
    }

    #[test]
    fn tail_keeps_the_end() {
        assert_eq!(tail("abcdef", 3), "…def");
        assert_eq!(tail("abc\n", 10), "abc");
    }
}
