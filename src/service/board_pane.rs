//! The board's pane in Herdr: the shortcut opens at most one per board, and it follows
//! the user.
//!
//! A pane that is moved keeps its process, and with it whatever the user has
//! typed, selected or opened on the board.
//!
//! Herdr's own focus and the tab that the user sees are two things. Focusing or
//! zooming a pane moves the focus only; the screen stays on its tab.

use std::fs::File;
use std::path::Path;

use anyhow::Context;

use crate::config;
use crate::domain::Board;
use crate::herdr::{Herdr, HerdrError, Pane, PaneLayout};

/// Pane token that holds the slug of the board shown in the pane.
///
/// Herdr does not say which panes belong to a plugin. The title "Scrum" would
/// be a poor substitute: after a Herdr restart it still names the pane, which
/// then runs a plain shell. The token is gone by then.
const BOARD_TOKEN: &str = "scrum_board";

/// What [`BOARD_TOKEN`] holds in place of a slug once the board of the pane is deleted. No
/// slug has a colon. Without the token, the pane would pass for one of the user's own: it
/// would close with its tab, and no shortcut would find the next board in it.
const NO_BOARD: &str = "board:deleted";

/// Pane token that holds the [`Covered`] pane.
const COVERED_TOKEN: &str = "scrum_board_over";

/// Pane token that holds the tab in which the board was opened. When the board
/// closes there, Herdr brings back the zoom of the pane under it.
const HOME_TOKEN: &str = "scrum_board_home";

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum BoardPane {
    Opened(String),
    /// It already was in the user's tab.
    Focused(String),
    Moved(String),
    /// It could not be moved, so the user was taken to it.
    Visited {
        pane: String,
        why: String,
    },
}

/// The pane that the user was in when they called the board. It gets the focus
/// back once the board is gone.
#[derive(Debug, Clone, PartialEq, Eq)]
struct Covered {
    pane: String,
    zoomed: bool,
}

impl Covered {
    /// What a board covers that comes to this tab now.
    fn in_tab(tab: &PaneLayout) -> Self {
        Self {
            pane: tab.focused_pane_id.clone(),
            zoomed: tab.zoomed,
        }
    }

    fn recorded_on(board: &Pane) -> Option<Self> {
        let token = board.tokens.get(COVERED_TOKEN)?;
        let pane = token.strip_suffix(":zoomed");
        Some(Self {
            pane: pane.unwrap_or(token).to_string(),
            zoomed: pane.is_some(),
        })
    }

    fn record(&self, herdr: &Herdr, board: &str) -> Result<(), HerdrError> {
        let zoomed = if self.zoomed { ":zoomed" } else { "" };
        herdr.pane_set_token(board, COVERED_TOKEN, &format!("{}{zoomed}", self.pane))
    }

    /// Give it the focus of its tab, at the size it had.
    fn restore(&self, herdr: &Herdr) -> Result<(), HerdrError> {
        // Herdr has no command that focuses just any pane, but a zoom does.
        herdr.pane_zoom(&self.pane, true)?;
        if !self.zoomed {
            herdr.pane_zoom(&self.pane, false)?;
        }
        Ok(())
    }
}

/// Show `board` in Herdr, over the pane `pressed_in`, in which the user pressed
/// the shortcut: bring its pane there from wherever it is, or open one.
pub fn show_board_pane(
    herdr: &Herdr,
    board: &Board,
    cwd: &Path,
    pressed_in: Option<&str>,
) -> anyhow::Result<BoardPane> {
    // Herdr runs an action on every key press, so two of them can overlap.
    // The second must not look for a pane before the first has tagged its own.
    let _lock = lock_board_panes()?;

    let here = pressed_in.and_then(|pane| herdr.pane_layout(pane).ok());
    let mut panes = herdr.panes().context("look for an open board pane")?.panes;
    panes.retain(|pane| pane.tokens.get(BOARD_TOKEN) == Some(&board.slug));
    // There are several once the user has changed to a board that was open already.
    // The one that they have in front of them is the one they mean.
    panes.sort_by_key(|pane| !here.as_ref().is_some_and(|here| here.has(&pane.pane_id)));
    for pane in panes {
        // It can close between the list and this call; then open a new one.
        if let Some(shown) = bring(herdr, &pane, here.as_ref())? {
            return Ok(shown);
        }
    }

    let opened = herdr
        .plugin_pane_open("board", cwd, &[])
        .context("open the board pane")?
        .plugin_pane
        .pane;
    let pane_id = opened.pane_id;
    herdr
        .pane_set_token(&pane_id, BOARD_TOKEN, &board.slug)
        .with_context(|| format!("mark {pane_id} as the board pane"))?;
    if let Some(home) = &opened.tab_id {
        // Best effort: only the size of a pane is at stake.
        let _ = herdr.pane_set_token(&pane_id, HOME_TOKEN, home);
    }
    // Herdr opens it where the user is by now, which may be another tab.
    if let Some(here) = here.filter(|here| opened.tab_id.as_ref() == Some(&here.tab_id)) {
        let _ = Covered::in_tab(&here).record(herdr, &pane_id);
    }
    Ok(BoardPane::Opened(pane_id))
}

fn lock_board_panes() -> anyhow::Result<File> {
    let path = config::board_pane_lock();
    let lock =
        File::create(&path).with_context(|| format!("create lock file {}", path.display()))?;
    lock.lock().context("lock the board pane")?;
    Ok(lock)
}

/// Bring the open board to the user, who is in the tab `here`. `None` if its
/// pane no longer exists.
fn bring(
    herdr: &Herdr,
    board: &Pane,
    here: Option<&PaneLayout>,
) -> anyhow::Result<Option<BoardPane>> {
    let pane = board.pane_id.clone();
    let why = match here {
        Some(here) if here.has(&pane) => {
            if herdr.plugin_pane_focus(&pane).is_err() {
                return Ok(None);
            }
            // Focus alone leaves the board at half size once the tab has lost
            // its zoom. Best effort: it is usable at any size.
            let _ = herdr.pane_zoom(&pane, true);
            if here.focused_pane_id != pane {
                let _ = Covered::in_tab(here).record(herdr, &pane);
            }
            return Ok(Some(BoardPane::Focused(pane)));
        }
        Some(here) => match move_over(herdr, board, here) {
            Ok(pane) => return Ok(Some(BoardPane::Moved(pane))),
            Err(error) => error.reason(),
        },
        None => "the pane with the focus is unknown".to_string(),
    };

    if herdr.plugin_pane_focus(&pane).is_err() {
        return Ok(None);
    }
    if let Some(tab) = &board.tab_id {
        herdr.tab_focus(tab).context("show the board's tab")?;
    }
    let _ = herdr.pane_zoom(&pane, true);
    Ok(Some(BoardPane::Visited { pane, why }))
}

/// Move the board over the pane with the focus in the tab `here`, and leave the
/// tab it comes from as it was without the board. Returns its new pane id.
fn move_over(herdr: &Herdr, board: &Pane, here: &PaneLayout) -> Result<String, HerdrError> {
    let there = herdr.pane_layout(&board.pane_id)?;
    // Herdr moves no pane between tabs while one is zoomed in either of them.
    let moved = unzoom(herdr, &there)
        .and_then(|()| unzoom(herdr, here))
        .and_then(|()| herdr.pane_move_beside(&board.pane_id, &here.tab_id, &here.focused_pane_id));
    let moved = match moved {
        Ok(moved) => moved,
        Err(error) => {
            rezoom(herdr, &there);
            rezoom(herdr, here);
            return Err(error);
        }
    };
    let pane = moved.pane.pane_id;
    let _ = herdr.pane_zoom(&pane, true);
    let _ = Covered::in_tab(here).record(herdr, &pane);

    if let Some(left) = moved.source_layout {
        tidy(herdr, board, &there, &left);
        // That took the focus along.
        let _ = herdr.plugin_pane_focus(&pane);
    }
    Ok(pane)
}

/// Make the tab that `board` has left look as if it had never been there.
/// `before` is the tab with the board, `left` without it.
fn tidy(herdr: &Herdr, board: &Pane, before: &PaneLayout, left: &PaneLayout) {
    let covered = Covered::recorded_on(board);
    // A tab stays zoomed when its focus goes from the board to another pane. So
    // that says nothing about the pane; what the tab was like before does.
    let zoomed = covered.as_ref().is_some_and(|covered| covered.zoomed);
    let pane = if before.focused_pane_id == board.pane_id {
        covered.map(|covered| covered.pane)
    } else {
        Some(before.focused_pane_id.clone())
    };
    if let Some(pane) = pane.filter(|pane| left.has(pane))
        && (zoomed || left.focused_pane_id != pane)
    {
        let _ = Covered { pane, zoomed }.restore(herdr);
    }
}

fn unzoom(herdr: &Herdr, tab: &PaneLayout) -> Result<(), HerdrError> {
    if !tab.zoomed {
        return Ok(());
    }
    herdr.pane_zoom(&tab.focused_pane_id, false)
}

/// Undo [`unzoom`]. Best effort: only the size of a pane is at stake.
fn rezoom(herdr: &Herdr, tab: &PaneLayout) {
    if tab.zoomed {
        let _ = herdr.pane_zoom(&tab.focused_pane_id, true);
    }
}

/// Record that the pane `own_pane` shows another board from now on, so that the
/// shortcut finds it from the repository of that one, and no longer from the one before.
///
/// A pane of the user's own, in which they ran `herdr-scrum board`, stays unmarked.
pub fn change_board_in_pane(herdr: &Herdr, own_pane: &str, board: &Board) -> anyhow::Result<()> {
    mark_again(herdr, own_pane, &board.slug)
}

/// Record that the board in the pane `own_pane` is deleted. The next one of the same
/// repository gets its slug, and the shortcut must not take this pane for the window of
/// that one.
pub fn give_up_board_in_pane(herdr: &Herdr, own_pane: &str) -> anyhow::Result<()> {
    mark_again(herdr, own_pane, NO_BOARD)
}

fn mark_again(herdr: &Herdr, own_pane: &str, mark: &str) -> anyhow::Result<()> {
    // A shortcut that has just opened the pane has yet to mark it.
    let _lock = lock_board_panes()?;
    // The id of a pane that has moved is an old one.
    let pane = herdr.pane(own_pane).context("look up the board pane")?;
    if pane.tokens.contains_key(BOARD_TOKEN) {
        herdr
            .pane_set_token(&pane.pane_id, BOARD_TOKEN, mark)
            .with_context(|| format!("mark {} as the board pane", pane.pane_id))?;
    }
    Ok(())
}

/// Take the user back to the pane under the board, which is about to quit in
/// `own_pane`.
///
/// Herdr does so by itself, but only for a board that has never moved: it goes
/// by the pane that the board was opened over.
pub fn leave_board_pane(herdr: &Herdr, own_pane: &str) {
    // A shortcut that is still bringing the board here has yet to record what it
    // covers now.
    let _lock = lock_board_panes();
    // The id of a pane that has moved is an old one. Herdr answers with the
    // current one.
    let Ok(board) = herdr.pane(own_pane) else {
        return;
    };
    let Some(covered) = Covered::recorded_on(&board) else {
        return;
    };
    let Ok(tab) = herdr.pane_layout(&board.pane_id) else {
        return;
    };
    // The user may have gone on to another pane, or closed the covered one.
    if tab.focused_pane_id != board.pane_id || !tab.has(&covered.pane) {
        return;
    }
    let home = board.tokens.get(HOME_TOKEN);
    if covered.zoomed && home.is_some_and(|home| *home != tab.tab_id) {
        // A tab loses its zoom when any of its panes closes, and away from home
        // Herdr does not bring it back. So the board closes in a tab of its own,
        // which goes with it. If it cannot move, only the zoom is lost.
        let _ = unzoom(herdr, &tab).and_then(|()| {
            herdr.pane_move_to_new_tab(&board.pane_id, Some(&tab.workspace_id), "Scrum", false)
        });
    }
    let _ = covered.restore(herdr);
}

/// Whether a board is open in this pane.
pub(super) fn shows_a_board(pane: &Pane) -> bool {
    pane.tokens.contains_key(BOARD_TOKEN)
}

/// Close a tab, but none of the boards in it: they get a tab of their own in the
/// same workspace.
pub fn close_tab(herdr: &Herdr, tab_id: &str) -> Result<(), HerdrError> {
    // Without the lock, the shortcut could bring a board in at the last moment.
    let _lock = lock_board_panes();
    move_boards_out(
        herdr,
        |pane| pane.tab_id.as_deref() == Some(tab_id),
        |pane| pane.workspace_id.clone(),
    )?;
    herdr.tab_close(tab_id)
}

/// Close a workspace, but none of the boards in it: they get a tab in the
/// workspace of the repository at `repo`, or a workspace if that has none.
pub fn close_workspace(
    herdr: &Herdr,
    workspace_id: &str,
    repo: Option<&Path>,
) -> Result<(), HerdrError> {
    let _lock = lock_board_panes();
    move_boards_out(
        herdr,
        |pane| pane.workspace_id.as_deref() == Some(workspace_id),
        |_| {
            let source = herdr.worktree_list(repo?).ok()?.source?;
            source.source_workspace_id.filter(|id| id != workspace_id)
        },
    )?;
    herdr.workspace_close(workspace_id)
}

/// Move every board in a `doomed` pane to a new tab of the workspace `to`.
fn move_boards_out(
    herdr: &Herdr,
    doomed: impl Fn(&Pane) -> bool,
    to: impl Fn(&Pane) -> Option<String>,
) -> Result<(), HerdrError> {
    let panes = herdr.panes()?.panes;
    let is_leaving = |pane: &Pane| doomed(pane) && shows_a_board(pane);
    if !panes.iter().any(is_leaving) {
        return Ok(());
    }
    for board in panes.iter().filter(|pane| is_leaving(pane)) {
        let tab = herdr.pane_layout(&board.pane_id)?;
        let moved = unzoom(herdr, &tab).and_then(|()| {
            // Take the user along if they are looking at the board, but do not
            // interrupt them anywhere else.
            let workspace = to(board);
            herdr.pane_move_to_new_tab(&board.pane_id, workspace.as_deref(), "Scrum", board.focused)
        });
        if let Err(error) = moved {
            rezoom(herdr, &tab);
            return Err(error);
        }
    }
    // Put the focus back where the user is.
    if let Some(focused) = panes.iter().find(|pane| pane.focused && !is_leaving(pane))
        && let Ok(tab) = herdr.pane_layout(&focused.pane_id)
    {
        let _ = herdr.pane_zoom(&tab.focused_pane_id, tab.zoomed);
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::test_script::write_script;

    /// A Herdr that answers `pane list`, `pane get` and `pane layout` with these
    /// results, and `pane move` with `moved`.
    fn herdr(dir: &Path, panes: &str, layout: &str, moved: bool) -> Herdr {
        let script = format!(
            r#"#!/bin/sh
echo "$*" >> '{calls}'
case "$1 $2" in
  "pane list") echo '{{"result":{{"panes":[{panes}]}}}}' ;;
  "pane get") echo '{{"result":{{"pane":{panes}}}}}' ;;
  "pane layout") echo '{{"result":{{"layout":{layout}}}}}' ;;
  "pane move") echo '{{"result":{{"move_result":{{"changed":{moved},"reason":"zoomed_tab"}}}}}}' ;;
esac
"#,
            calls = dir.join("calls").display()
        );
        let path = dir.join("herdr");
        write_script(&path, script);
        config::TEST_HERDR_BIN.set(path.to_string_lossy().into_owned());
        Herdr::new()
    }

    /// The calls that change something.
    fn changes(dir: &Path) -> Vec<String> {
        let calls = std::fs::read_to_string(dir.join("calls")).expect("calls");
        calls
            .lines()
            .filter(|call| {
                !["pane list", "pane get", "pane layout"]
                    .iter()
                    .any(|query| call.starts_with(query))
            })
            .map(str::to_string)
            .collect()
    }

    const TAB: &str = r#"{"workspace_id":"w1","tab_id":"w1:t1","focused_pane_id":"w1:p2","zoomed":true,
        "panes":[{"pane_id":"w1:p1"},{"pane_id":"w1:p2"}]}"#;

    /// Quit a board in `w1:p2` that was opened in the tab `home`.
    fn quit(covered: &str, home: &str, layout: &str, moved: bool) -> Vec<String> {
        let dir = tempfile::tempdir().expect("tempdir");
        let board = format!(
            r#"{{"pane_id":"w1:p2","tokens":{{"scrum_board":"a","scrum_board_over":"{covered}","scrum_board_home":"{home}"}}}}"#
        );
        leave_board_pane(&herdr(dir.path(), &board, layout, moved), "w5:p9");
        changes(dir.path())
    }

    #[test]
    fn quitting_leads_back_to_the_covered_pane() {
        let quit = |covered: &str, layout: &str| quit(covered, "w1:t1", layout, true);

        assert_eq!(quit("w1:p1:zoomed", TAB), ["pane zoom w1:p1 --on"]);
        assert_eq!(
            quit("w1:p1", TAB),
            ["pane zoom w1:p1 --on", "pane zoom w1:p1 --off"]
        );
        // The covered pane is closed, or the user has gone to another one.
        assert!(quit("w1:p7", TAB).is_empty());
        let elsewhere = TAB.replace(r#"d":"w1:p2","z"#, r#"d":"w1:p1","z"#);
        assert_ne!(elsewhere, TAB);
        assert!(quit("w1:p1", &elsewhere).is_empty());
    }

    /// The pane of the board closes last, and would take the zoom of the tab
    /// along if it were still there.
    #[test]
    fn a_board_away_from_home_gets_out_of_a_zoomed_tab_before_it_quits() {
        assert_eq!(
            quit("w1:p1:zoomed", "w5:t1", TAB, true),
            [
                "pane zoom w1:p2 --off",
                "pane move w1:p2 --new-tab --workspace w1 --label Scrum --no-focus",
                "pane zoom w1:p1 --on",
            ]
        );
        // The covered pane gets the focus even if the board cannot get out.
        let refused = quit("w1:p1:zoomed", "w5:t1", TAB, false);
        assert_eq!(refused.last().expect("calls"), "pane zoom w1:p1 --on");
        // Without a zoom to keep, the board stays until it closes.
        assert_eq!(
            quit("w1:p1", "w5:t1", TAB, true),
            ["pane zoom w1:p1 --on", "pane zoom w1:p1 --off"]
        );
    }

    /// `herdr-scrum board` also runs in a pane of the user's own.
    #[test]
    fn quitting_a_board_that_covers_nothing_changes_nothing() {
        let dir = tempfile::tempdir().expect("tempdir");
        let herdr = herdr(dir.path(), r#"{"pane_id":"w1:p2"}"#, TAB, true);

        leave_board_pane(&herdr, "w1:p2");

        assert!(changes(dir.path()).is_empty());
    }

    #[test]
    fn only_a_marked_pane_is_marked_again() {
        let board = Board {
            id: 2,
            slug: "web".to_string(),
            name: "Web".to_string(),
            repo_root: None,
            workspace_id: None,
            created_at: "2026-12-10T00:00:00Z".to_string(),
            archived_at: None,
        };
        // The id that the pane had before it moved.
        let own_pane = "w5:p9";
        let change = |tokens: &str, to: Option<&Board>| {
            let dir = tempfile::tempdir().expect("tempdir");
            let pane = format!(r#"{{"pane_id":"w1:p2","tokens":{{{tokens}}}}}"#);
            let herdr = herdr(dir.path(), &pane, TAB, true);
            let changed = match to {
                Some(board) => change_board_in_pane(&herdr, own_pane, board),
                None => give_up_board_in_pane(&herdr, own_pane),
            };
            changed.expect("change");
            changes(dir.path())
        };
        let deleted = format!(r#""scrum_board":"{NO_BOARD}""#);
        for (before, to, after) in [
            (r#""scrum_board":"api""#, Some(&board), "web"),
            (r#""scrum_board":"api""#, None, NO_BOARD),
            (&deleted, Some(&board), "web"),
        ] {
            let [mark] = &change(before, to)[..] else {
                panic!("one change");
            };
            assert!(mark.starts_with("pane report-metadata w1:p2 "), "{mark}");
            let token = format!("--token scrum_board={after}");
            assert!(mark.ends_with(&token), "{mark}");
        }
        for to in [Some(&board), None] {
            assert!(change("", to).is_empty());
        }
    }

    fn close(board_focused: bool, moved: bool) -> (Result<(), HerdrError>, Vec<String>) {
        close_with("a", board_focused, moved)
    }

    fn close_with(
        mark: &str,
        board_focused: bool,
        moved: bool,
    ) -> (Result<(), HerdrError>, Vec<String>) {
        let dir = tempfile::tempdir().expect("tempdir");
        let panes = format!(
            r#"{{"pane_id":"w1:p2","tab_id":"w1:t1","workspace_id":"w1","focused":{board_focused},"tokens":{{"scrum_board":"{mark}"}}}},
               {{"pane_id":"w3:p1","tab_id":"w3:t1","workspace_id":"w3","focused":{}}}"#,
            !board_focused
        );
        let herdr = herdr(dir.path(), &panes, TAB, moved);
        let result = close_tab(&herdr, "w1:t1");
        (result, changes(dir.path()))
    }

    /// Also one whose own board is deleted: the user can go on with another one there.
    #[test]
    fn a_board_gets_out_of_a_tab_that_closes() {
        for mark in ["a", NO_BOARD] {
            let (result, calls) = close_with(mark, true, true);
            result.expect("closes");
            assert_eq!(
                calls,
                [
                    "pane zoom w1:p2 --off",
                    "pane move w1:p2 --new-tab --workspace w1 --label Scrum --focus",
                    "tab close w1:t1",
                ]
            );
        }
    }

    #[test]
    fn a_board_nobody_looks_at_moves_without_taking_the_user_along() {
        let (result, calls) = close(false, true);
        result.expect("closes");
        assert_eq!(
            calls[1],
            "pane move w1:p2 --new-tab --workspace w1 --label Scrum --no-focus"
        );
        assert_eq!(calls.last().expect("calls"), "tab close w1:t1");
    }

    #[test]
    fn a_tab_stays_open_while_its_board_cannot_move() {
        let (result, calls) = close(true, false);
        let error = result.expect_err("must not close");
        assert!(matches!(error, HerdrError::Refused { .. }), "{error}");
        assert_eq!(calls.last().expect("calls"), "pane zoom w1:p2 --on");
    }
}
