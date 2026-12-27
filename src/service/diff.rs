//! Showing an item's changes with the user's own tool, in a pane over the board.

use std::path::{Path, PathBuf};

use anyhow::{Context, anyhow};

use super::finalize::shell_quote;
use super::start::{expand_prompt_template, worktree_branch};
use super::worktree::{item_worktree_path, local_branch_exists, started_base_branch};
use crate::config::Config;
use crate::domain::{Board, Item};
use crate::herdr::Herdr;

/// Tells `scripts/show-diff.sh` what to run.
const COMMAND_VARIABLE: &str = "HERDR_SCRUM_DIFF_COMMAND";

/// Run `[ui] diff_command` for `item` in a pane that gives the board back when
/// it closes.
pub fn show_diff(herdr: &Herdr, board: &Board, item: &Item, config: &Config) -> anyhow::Result<()> {
    let (cwd, command) = diff_command(board, item, config)?;
    herdr
        .plugin_pane_open("diff", &cwd, &[(COMMAND_VARIABLE, &command)])
        .context("open the diff pane")?;
    Ok(())
}

/// The shell command for `item`, and where to run it: in the item's worktree,
/// or in the main checkout once that is gone.
fn diff_command(board: &Board, item: &Item, config: &Config) -> anyhow::Result<(PathBuf, String)> {
    let repo = board
        .repo_root
        .as_deref()
        .map(Path::new)
        .ok_or_else(|| anyhow!("board {} has no repository", board.slug))?;
    let branch = worktree_branch(board, item);
    if !local_branch_exists(repo, &branch) {
        return Err(anyhow!(
            "{} has no branch {branch}; only items started in worktree mode have changes of their own",
            item.key
        ));
    }
    let base = started_base_branch(repo, item, config.base_branch_for(&board.slug).as_deref())?;

    let template = config.ui.diff_command();
    // Git lists a worktree until it is pruned, even if its directory is gone.
    let worktree = item_worktree_path(board, item).filter(|path| path.is_dir());
    if worktree.is_none() && template.contains("{worktree}") {
        return Err(anyhow!(
            "{} has no worktree any more, and [ui] diff_command needs it",
            item.key
        ));
    }
    let cwd = worktree.unwrap_or_else(|| repo.to_path_buf());

    let command = expand_prompt_template(
        template,
        &[
            ("base", shell_word(&base)),
            ("branch", shell_word(&branch)),
            ("worktree", shell_word(&cwd.to_string_lossy())),
            ("key", shell_word(&item.key)),
            ("board", shell_word(&board.slug)),
        ],
    );
    Ok((cwd, command))
}

/// `text` as one word of a shell command. It is quoted only if it has to be, so
/// that a placeholder usually works inside the user's own quotes as well.
fn shell_word(text: &str) -> String {
    let plain = |c: char| c.is_alphanumeric() || "-_./+@%:,=".contains(c);
    if !text.is_empty() && text.chars().all(plain) {
        text.to_string()
    } else {
        shell_quote(text)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::process::Command;

    use crate::domain::{ItemKind, NewItem};
    use crate::store::Store;

    /// S-1 of a board on a repository whose `main` has one commit.
    struct Desk {
        root: tempfile::TempDir,
        board: Board,
        item: Item,
        config: Config,
    }

    impl Desk {
        fn new() -> Self {
            let root = tempfile::tempdir().expect("tempdir");
            let repo = root.path().join("repo");
            std::fs::create_dir(&repo).expect("repo");
            let mut store = Store::open_in_memory().expect("store");
            let board = store
                .get_or_create_board("demo", "Demo", Some(&repo))
                .expect("board");
            let new = NewItem {
                kind: ItemKind::Task,
                title: "task".to_string(),
                description: None,
                acceptance: None,
                priority: 3,
                points: None,
                labels: Vec::new(),
                external_ref: None,
                workspace_id: None,
                pane_id: None,
                tab_id: None,
                agent_name: None,
                due_on: None,
                estimate_minutes: None,
                spent_minutes: None,
                goal_item: false,
            };
            let item = store.create_item(board.id, &new, None).expect("item");
            let desk = Self {
                root,
                board,
                item,
                config: Config::default(),
            };
            desk.git(&["init", "-q", "-b", "main"]);
            desk.git(&["commit", "-q", "--allow-empty", "-m", "init"]);
            desk
        }

        fn repo(&self) -> PathBuf {
            self.root.path().join("repo")
        }

        fn git(&self, args: &[&str]) {
            let status = Command::new("git")
                .arg("-C")
                .arg(self.repo())
                .args(["-c", "user.name=Test", "-c", "user.email=test@example.com"])
                .args(args)
                .status()
                .expect("run git");
            assert!(status.success(), "git {args:?} failed");
        }

        /// Give the item a worktree with a space in its path.
        fn start(&self) -> PathBuf {
            let path = self.root.path().join("work tree");
            let name = path.to_string_lossy().into_owned();
            self.git(&["worktree", "add", "-q", "-b", "scrum/demo/s-1", &name]);
            path.canonicalize().expect("worktree")
        }

        fn command(&self, template: &str) -> Result<(PathBuf, String), String> {
            let mut config = self.config.clone();
            config.ui.diff_command = Some(template.to_string());
            diff_command(&self.board, &self.item, &config).map_err(|error| error.to_string())
        }
    }

    #[test]
    fn the_default_compares_the_branch_with_its_base() {
        let mut desk = Desk::new();
        let worktree = desk.start();

        // No recorded base: what a start would use now.
        let (cwd, command) = diff_command(&desk.board, &desk.item, &desk.config).expect("command");
        assert_eq!(cwd.canonicalize().expect("cwd"), worktree);
        assert_eq!(command, "git diff main...scrum/demo/s-1");

        desk.item.base_branch = Some("develop".to_string());
        let (_, command) = diff_command(&desk.board, &desk.item, &desk.config).expect("command");
        assert_eq!(command, "git diff develop...scrum/demo/s-1");
    }

    #[test]
    fn values_reach_the_tool_as_single_words() {
        let mut desk = Desk::new();
        let worktree = desk.start();
        desk.item.base_branch = Some("it's;exit".to_string());

        let template = "printf '%s|' {base} {branch} {worktree} {key} {board} {other}";
        let (cwd, command) = desk.command(template).expect("command");
        let output = Command::new("sh")
            .args(["-c", &command])
            .current_dir(cwd)
            .output()
            .expect("run");
        let output = String::from_utf8(output.stdout).expect("utf-8");
        let words: Vec<&str> = output.split('|').collect();
        assert_eq!(words[..2], ["it's;exit", "scrum/demo/s-1"]);
        assert_eq!(
            Path::new(words[2]).canonicalize().expect("path"),
            worktree,
            "{output}"
        );
        assert_eq!(words[3..], ["S-1", "demo", "{other}", ""]);
    }

    #[test]
    fn an_item_without_a_branch_has_no_diff() {
        let desk = Desk::new();
        let error = desk.command("git diff").expect_err("nothing to compare");
        assert!(error.contains("no branch scrum/demo/s-1"), "{error}");
    }

    #[test]
    fn the_branch_can_be_compared_after_its_worktree_is_gone() {
        let desk = Desk::new();
        let worktree = desk.start();
        // Git still lists it, as after an `rm -r` by hand.
        std::fs::remove_dir_all(worktree).expect("remove");

        let (cwd, _) = desk.command("git diff {base}...{branch}").expect("command");
        assert_eq!(cwd, desk.repo());

        let error = desk.command("tool {worktree}").expect_err("no worktree");
        assert!(error.contains("no worktree any more"), "{error}");
    }
}
