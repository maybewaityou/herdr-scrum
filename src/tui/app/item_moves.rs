//! Moving items: status moves, ranking, marks, batch moves, archiving and undo.

use super::App;
use super::forms::{BatchMovePicker, MovePicker, PendingArchive};
use super::view::{Place, ReadyPlace};
use crate::domain::{Item, Status, allowed_transitions};
use crate::herdr::Herdr;
use crate::service::dod::why_uncheckable;
use crate::service::moves;
use crate::service::{
    LeftOpen, MoveOptions, MoveOutcome, move_many, move_one, refresh_workspace_summary,
    release_item,
};
use crate::store::ReorderTarget;
use crate::tui::ui::{self, StatusText, status_text};

/// Last single-item move, used by Ctrl-Z.
#[derive(Debug, Clone)]
pub struct UndoMove {
    pub key: String,
    pub from: Status,
    pub to: Status,
}

impl App {
    pub(super) fn rank_selected(&mut self, down: bool) {
        if self.guard_read_only() {
            return;
        }
        let Some(item) = self.view.selected_item().cloned() else {
            self.view.error(status_text!("no item selected"));
            return;
        };
        let place = self.view.places.get(&item.id).copied();
        // The rank would change, but nothing on the board.
        let sorted = match item.column() {
            Status::Ready => match place {
                Some(Place::Ready(ReadyPlace::Starting)) => Some(status_text!(
                    "{} is being started; it cannot be reordered",
                    item.key
                )),
                Some(Place::Ready(
                    ReadyPlace::WaitsForRoom { .. } | ReadyPlace::WaitsForMore(_),
                )) => Some(status_text!(
                    "{} is sorted by its place in the start queue; it cannot be reordered",
                    item.key
                )),
                _ => None,
            },
            Status::InProgress | Status::Blocked => Some(status_text!(
                "{} is sorted by how long its items have been there; they cannot be reordered",
                ui::status_label(item.column())
            )),
            Status::Review => Some(status_text!(
                "Review is sorted by what is dealt with first; its items cannot be reordered"
            )),
            Status::Done => Some(status_text!(
                "Done is sorted by completion time; its items cannot be reordered"
            )),
            _ => None,
        };
        if let Some(sorted) = sorted {
            self.view.error(sorted);
            return;
        }

        let neighbor_key = {
            let column = self.view.items_in_column(self.view.selected_col);
            let candidates: Vec<&Item> = column
                .iter()
                .copied()
                .filter(|candidate| {
                    candidate.status == item.status
                        && candidate.priority == item.priority
                        && self.view.places.get(&candidate.id).copied() == place
                })
                .collect();
            let Some(index) = candidates
                .iter()
                .position(|candidate| candidate.id == item.id)
            else {
                return;
            };
            let neighbor = if down {
                candidates.get(index + 1)
            } else {
                index.checked_sub(1).and_then(|index| candidates.get(index))
            };
            neighbor.map(|neighbor| neighbor.key.clone())
        };

        let Some(neighbor_key) = neighbor_key else {
            self.view.info(if down {
                status_text!(
                    "{} is already at the bottom of its priority group",
                    item.key
                )
            } else {
                status_text!("{} is already at the top of its priority group", item.key)
            });
            return;
        };

        let target = if down {
            ReorderTarget::After(neighbor_key)
        } else {
            ReorderTarget::Before(neighbor_key)
        };
        match self.store.reorder_item(self.board.id, &item.key, target) {
            Ok(updated) => {
                self.view.info(status_text!(
                    "{} moved (rank {})",
                    updated.key,
                    updated.rank
                ));
                self.pending_select = Some(updated.key);
                self.reload_requested = true;
            }
            Err(error) => self.view.error(status_text!("rank: {}", error)),
        }
    }

    pub(super) fn toggle_mark(&mut self) {
        if self.guard_read_only() {
            return;
        }
        let Some(key) = self.view.selected_item().map(|item| item.key.clone()) else {
            self.view.error(status_text!("no item selected"));
            return;
        };
        // The header counts the marks and the footer has the keys for them.
        if !self.view.marked.remove(&key) {
            self.view.marked.insert(key);
        }
    }

    fn open_batch_move_picker(&mut self) {
        let mut keys: Vec<String> = self.view.marked.iter().cloned().collect();
        keys.sort();
        if keys.is_empty() {
            self.view.error(status_text!("no items marked"));
            return;
        }

        let items: Vec<&Item> = keys
            .iter()
            .filter_map(|key| self.view.items.iter().find(|item| &item.key == key))
            .collect();
        if items.len() != keys.len() {
            self.view.error(status_text!(
                "some marked items are not visible; reload with r"
            ));
            return;
        }
        if let Some(archived) = items.iter().find(|item| item.archived_at.is_some()) {
            self.view.error(status_text!(
                "{} is archived; restore it first (Space · A)",
                archived.key
            ));
            return;
        }

        let mut options: Option<Vec<Status>> = None;
        for item in &items {
            let allowed: Vec<Status> = allowed_transitions(item.status)
                .into_iter()
                .filter(|status| *status != Status::Blocked)
                .collect();
            options = Some(match options {
                None => allowed,
                Some(current) => current
                    .into_iter()
                    .filter(|status| allowed.contains(status))
                    .collect(),
            });
        }
        let options = options.unwrap_or_default();
        if options.is_empty() {
            self.view.error(status_text!(
                "the marked items have no legal move in common"
            ));
            return;
        }

        self.view.batch_move = Some(BatchMovePicker {
            item_keys: keys,
            options,
            selected: 0,
        });
    }

    pub(super) fn submit_batch_move(&mut self, keys: Vec<String>, target: Status) {
        let config = self.config.clone();
        if target == Status::Done && moves::done_gate_runs_checks(&config, &self.board) {
            self.view.error(status_text!(
                "batch Done is disabled while Definition of Done checks are enabled; \
                 accept Review items one at a time (or use the CLI)"
            ));
            return;
        }
        match move_many(
            &mut self.store,
            &self.board,
            &config,
            &keys,
            target,
            MoveOptions::default(),
        ) {
            Ok(outcome) => {
                self.last_move = None;
                self.view.marked.clear();
                self.pending_select = outcome.items.first().map(|item| item.key.clone());
                let mut message = status_text!(
                    "moved {} item(s) to {}",
                    outcome.items.len(),
                    ui::status_label(target)
                );
                if !outcome.warnings.is_empty() {
                    let warnings: Vec<StatusText> = outcome
                        .warnings
                        .iter()
                        .map(|warning| StatusText::in_config(&self.config, warning))
                        .collect();
                    message.push(StatusText::joined(&warnings, "; "));
                }
                message.push_left_open(&outcome.left_open);
                for notice in &outcome.review_notices {
                    message.push(StatusText::verbatim(notice.to_string()));
                }
                self.view.info(message);
                self.reload_requested = true;
            }
            Err(error) => {
                let why = self.explain(&error);
                self.view.error(status_text!("batch move: {}", why));
            }
        }
    }

    /// Archive marked items, or restore them when they are already archived.
    ///
    /// The Archived column doubles as the restore surface: marking an archived
    /// card and pressing `A` brings it back instead of archiving it again.
    pub(super) fn archive_marked(&mut self) {
        if self.guard_read_only() {
            return;
        }
        let mut keys: Vec<String> = self.view.marked.iter().cloned().collect();
        keys.sort();
        if keys.is_empty() {
            self.view
                .error(status_text!("mark items with Space before archiving"));
            return;
        }

        // Restoring is harmless, but archiving work that is already in the
        // flow changes sprint accounting (remaining, WIP, close carryover).
        let active: Vec<(String, Status)> = keys
            .iter()
            .filter_map(|key| self.view.items.iter().find(|item| &item.key == key))
            .filter(|item| item.archived_at.is_none() && item.status.is_in_flight())
            .map(|item| (item.key.clone(), item.column()))
            .collect();
        if active.is_empty() {
            self.apply_archive(keys);
        } else {
            self.view.pending_archive = Some(PendingArchive { keys, active });
        }
    }

    pub(super) fn apply_archive(&mut self, keys: Vec<String>) {
        let herdr = Herdr::new();
        let mut archived = 0;
        let mut restored = 0;
        let mut restored_from_closed = 0;
        let mut left_open = LeftOpen::default();
        for key in &keys {
            let Ok(Some(before)) = self.store.get_item(self.board.id, key) else {
                continue;
            };
            if before.archived_at.is_some() {
                match self.store.unarchive_item(self.board.id, key) {
                    Ok(item) => {
                        // In-flight work from a closed sprint is carried over
                        // to the backlog on restore; say so, because it will
                        // not reappear where it was archived.
                        if item.sprint_id != before.sprint_id {
                            restored_from_closed += 1;
                        }
                        restored += 1;
                    }
                    Err(error) => {
                        self.view.error(status_text!("restore {}: {}", key, error));
                        return;
                    }
                }
                continue;
            }
            match self.store.archive_item(self.board.id, key) {
                Ok(item) => {
                    let mode = self.workspace_mode_of(&before);
                    release_item(&herdr, &self.store, &before, mode, &mut left_open);
                    if item.workspace_id.is_some()
                        || item.tab_id.is_some()
                        || item.pane_id.is_some()
                        || item.agent_name.is_some()
                    {
                        let _ = self.store.unlink_item(self.board.id, &item.key);
                    }
                    archived += 1;
                }
                Err(error) => {
                    self.view.error(status_text!("archive {}: {}", key, error));
                    return;
                }
            }
        }
        refresh_workspace_summary(&herdr, &self.store, &self.board, self.workspace_mode());
        self.view.marked.clear();
        let mut message = StatusText::default();
        if archived > 0 || restored == 0 {
            message.push(status_text!("archived {} item(s)", archived));
        }
        if restored > 0 {
            message.push(status_text!("restored {} item(s)", restored));
        }
        if restored_from_closed > 0 {
            message.push(status_text!(
                "{} from closed sprint(s) returned to the backlog",
                restored_from_closed
            ));
        }
        message.push_left_open(&left_open);
        self.view.info(message);
        self.reload_requested = true;
    }

    /// Move one item through the shared move service (guards, warnings and
    /// Herdr side effects). Review -> Done goes through `spawn_done_flow`.
    pub(super) fn move_with_side_effects(
        &mut self,
        key: &str,
        to: Status,
        options: MoveOptions,
    ) -> anyhow::Result<MoveOutcome> {
        let config = self.config.clone();
        move_one(&mut self.store, &self.board, &config, key, to, options)
    }

    pub(super) fn undo_last_move(&mut self) {
        if self.guard_on_main_machine() {
            return;
        }
        let Some(undo) = self.last_move.clone() else {
            self.view.info(status_text!("nothing to undo"));
            return;
        };
        if self.guard_read_only() {
            return;
        }
        let options = MoveOptions {
            undo: true,
            ..MoveOptions::default()
        };
        match self.store.get_item(self.board.id, &undo.key) {
            Ok(Some(item)) if item.status == undo.to => {
                match self
                    .move_with_side_effects(&undo.key, undo.from, options)
                    .map(|outcome| (outcome.items.into_iter().next(), outcome.left_open))
                {
                    Ok((Some(item), left_open)) => {
                        self.last_move = None;
                        self.pending_select = Some(item.key.clone());
                        let mut message = status_text!(
                            "undid {} -> {}",
                            item.key,
                            ui::status_label(item.column())
                        );
                        message.push_left_open(&left_open);
                        self.view.info(message);
                        self.reload_requested = true;
                    }
                    Ok((None, _)) => self.reload_requested = true,
                    Err(error) => self.view.error(status_text!("undo: {}", error)),
                }
            }
            Ok(Some(item)) => self.view.info(status_text!(
                "cannot undo: {} is now {}",
                item.key,
                ui::status_label(item.column())
            )),
            Ok(None) => self
                .view
                .error(status_text!("cannot undo: {} no longer exists", undo.key)),
            Err(error) => self.view.error(status_text!("undo: {}", error)),
        }
    }

    pub(super) fn open_move_picker(&mut self) {
        if self.guard_read_only() {
            return;
        }
        if !self.view.marked.is_empty() {
            self.open_batch_move_picker();
            return;
        }
        let Some((key, from)) = self
            .view
            .selected_item()
            .map(|item| (item.key.clone(), item.status))
        else {
            self.view.error(status_text!("no item selected"));
            return;
        };
        let options = allowed_transitions(from);
        if options.is_empty() {
            self.view
                .error(status_text!("{} has no available transitions", key));
            return;
        }
        self.view.move_picker = Some(MovePicker {
            item_key: key,
            from,
            options,
            selected: 0,
        });
    }

    pub(super) fn request_done(&mut self) {
        if self.guard_read_only() {
            return;
        }
        let Some(item) = self.view.selected_item().cloned() else {
            self.view.error(status_text!("no item selected"));
            return;
        };
        if item.status != Status::Review {
            self.view.error(status_text!(
                "{} is {}; Done can only be accepted from Review",
                item.key,
                ui::status_label(item.column())
            ));
        } else if !self.show_merge(&item) {
            // What cannot be read here is an error once the human has accepted.
            let refused = why_uncheckable(&self.store, &self.config, &self.board, &item);
            let refused = refused.ok().flatten();
            self.view.done_uncheckable = refused.map(|refusal| self.explain(&refusal.into()));
            self.view.pending_done = Some(item.key);
            self.view.done_scroll.set(0);
        }
    }
}

#[cfg(test)]
mod tests {
    use std::process::Command;

    use crossterm::event::{KeyCode, KeyModifiers};

    use crate::domain::Status;
    use crate::process;
    use crate::store::{ItemFilter, SprintFilter, Store};
    use crate::tui::app::App;
    use crate::tui::app::item_moves::UndoMove;
    use crate::tui::app::test_support::*;
    use crate::tui::app::view::{BoardColumn, SprintView};
    use crate::tui::ui::in_chinese;

    /// The status line has no room for the command, so it has to be here in full.
    #[test]
    fn the_done_dialog_says_how_to_get_the_worktree_back() {
        let dir = tempfile::tempdir().expect("dir");
        let repo = dir.path().join("demo");
        let git = |args: &[&str]| {
            let mut git = Command::new("git");
            git.arg("-C").arg(dir.path()).args(args);
            for who in ["AUTHOR", "COMMITTER"] {
                git.env(format!("GIT_{who}_NAME"), "Test");
                git.env(format!("GIT_{who}_EMAIL"), "test@example.com");
            }
            let output = process::output(&mut git).expect("run git");
            assert!(output.status.success(), "{args:?}: {output:?}");
        };
        git(&["init", "-q", "-b", "main", "demo"]);
        git(&["-C", "demo", "commit", "-q", "--allow-empty", "-m", "one"]);

        let mut store = Store::open_in_memory().expect("store");
        let board = store.get_or_create_board("demo", "Demo", Some(&repo));
        let board = board.expect("board");
        let new = sample_new_item("work");
        store.create_item(board.id, &new, None).expect("item");
        for status in [Status::Ready, Status::InProgress, Status::Review] {
            store.move_item(board.id, "S-1", status).expect("move");
        }
        let config = "workspace_mode = \"worktree\"\n\
                      [dod]\nitems = [{ text = \"tests pass\", check = \"true\" }]\n";
        let config = toml::from_str(config).expect("settings");
        let mut app = App::for_board(store, board, config);
        app.reload();
        app.select_item("S-1");
        // Without the ends of its lines, where the text goes on.
        let dialog = |app: &mut App| -> String {
            app.handle_key(KeyCode::Char('d'), KeyModifiers::NONE);
            assert!(app.view.pending_done.is_some(), "{}", app.view.status);
            let shown = shown(app);
            app.handle_key(KeyCode::Esc, KeyModifiers::NONE);
            // It is wider than the columns behind it, and narrower than the header above.
            let in_dialog = |line: &str| {
                let mut parts = line.split('│').map(|part| (part.chars().count(), part));
                let part = parts.find(|(width, _)| (40..100).contains(width));
                part.map(|(_, part)| part.to_string())
            };
            let text: String = shown.lines().filter_map(in_dialog).collect();
            text.chars().filter(|c| !c.is_whitespace()).collect()
        };
        let command = format!(
            "`herdrworktreecreate--cwd'{}'--branch'scrum/demo/s-1'--no-focus`",
            repo.display()
        );

        // There is nothing but the main checkout.
        let as_always = "acceptingrunsthechecksnotyetpassed";
        assert!(dialog(&mut app).contains(as_always));
        git(&["-C", "demo", "branch", "scrum/demo/s-1"]);
        let english = dialog(&mut app);
        let expected = "S-1cannotbechecked:itsbranchhasnoworktreehere;openitagainwith";
        let expected = format!("{expected}{command}");
        assert!(english.contains(&expected), "{english}");
        assert!(!english.contains(as_always), "{english}");
        let chinese = in_chinese(|| dialog(&mut app));
        let expected =
            format!("无法校验S-1：它的分支在这里没有worktree；用这条命令开回来：{command}");
        assert!(chinese.contains(&expected), "{chinese}");
    }

    #[test]
    fn bracket_keys_reorder_within_a_priority_group() {
        let mut app = test_app();
        for title in ["first", "second", "third"] {
            app.store
                .create_item(app.board.id, &sample_new_item(title), None)
                .expect("item");
        }
        for key in ["S-1", "S-2", "S-3"] {
            app.store
                .move_item(app.board.id, key, Status::Ready)
                .expect("ready");
        }
        let filter = ItemFilter {
            status: Some(Status::Ready),
            sprint: SprintFilter::All,
            include_archived: false,
        };
        app.view.items = app.store.list_items(app.board.id, filter).expect("items");
        app.view.sprint_view = SprintView::All;
        app.view.selected_col = 1; // Ready
        app.view.selected_row = 0;

        app.handle_key(KeyCode::Char(']'), KeyModifiers::NONE);

        let keys: Vec<String> = app
            .store
            .list_items(app.board.id, filter)
            .expect("items")
            .into_iter()
            .map(|item| item.key)
            .collect();
        assert_eq!(keys, vec!["S-2", "S-1", "S-3"]);
    }

    /// `item list` still goes by the rank, so it must not change unnoticed.
    #[test]
    fn bracket_keys_leave_review_and_done_alone() {
        let mut app = test_app();
        for key in ["S-1", "S-2"] {
            app.store
                .create_item(app.board.id, &sample_new_item(key), None)
                .expect("item");
            for status in [Status::Ready, Status::InProgress] {
                app.store
                    .move_item(app.board.id, key, status)
                    .expect("move");
            }
        }
        for (status, why) in [
            (
                Status::Review,
                "Review is sorted by what is dealt with first; its items cannot be reordered",
            ),
            (
                Status::Done,
                "Done is sorted by completion time; its items cannot be reordered",
            ),
        ] {
            for key in ["S-1", "S-2"] {
                app.store
                    .move_item(app.board.id, key, status)
                    .expect("move");
            }
            for (key, code) in [("S-1", ']'), ("S-2", '['), ("S-1", '[')] {
                load_all_items(&mut app);
                app.select_item(key);
                app.view.clear_status();

                app.handle_key(KeyCode::Char(code), KeyModifiers::NONE);

                assert_eq!(app.view.status, why);
                assert!(!app.reload_requested);
                load_all_items(&mut app);
                assert!(app.view.items.iter().all(|item| item.rank == 0));
            }
        }
    }

    #[test]
    fn space_marks_items_and_batch_moves_them() {
        let mut app = test_app();
        for title in ["first", "second"] {
            app.store
                .create_item(app.board.id, &sample_new_item(title), None)
                .expect("item");
        }
        for key in ["S-1", "S-2"] {
            app.store
                .move_item(app.board.id, key, Status::Ready)
                .expect("ready");
        }
        let filter = ItemFilter {
            status: Some(Status::Ready),
            sprint: SprintFilter::All,
            include_archived: false,
        };
        app.view.items = app.store.list_items(app.board.id, filter).expect("items");
        app.view.sprint_view = SprintView::All;
        app.view.selected_col = 1;
        app.view.selected_row = 0;

        app.handle_key(KeyCode::Char(' '), KeyModifiers::NONE);
        assert!(app.view.marked.contains("S-1"));
        app.handle_key(KeyCode::Down, KeyModifiers::NONE);
        app.handle_key(KeyCode::Char(' '), KeyModifiers::NONE);
        assert_eq!(app.view.marked.len(), 2);

        app.open_batch_move_picker();
        let picker = app.view.batch_move.as_ref().expect("batch picker");
        let index = picker
            .options
            .iter()
            .position(|status| *status == Status::InProgress)
            .expect("in progress option");
        app.view.batch_move.as_mut().expect("picker").selected = index;

        app.handle_key(KeyCode::Enter, KeyModifiers::NONE);

        let statuses: Vec<Status> = app
            .store
            .list_items(app.board.id, filter)
            .expect("items")
            .into_iter()
            .map(|item| item.status)
            .collect();
        assert!(statuses.iter().all(|status| *status == Status::InProgress));
        assert!(app.view.marked.is_empty());
    }

    /// An undo skips the same rules as `--force`, but nobody has overridden them.
    #[test]
    fn ctrl_z_is_an_undo_in_the_history_and_not_forced() {
        use Status::{Backlog, InProgress, Ready};

        for (from, to) in [(Ready, Backlog), (InProgress, Ready)] {
            let mut app = test_app();
            app.config = toml::from_str("[dor]\nrequire_acceptance = true\nenforce = \"block\"")
                .expect("config");
            let board = app.board.id;
            for title in ["work", "blocker"] {
                app.store
                    .create_item(board, &sample_new_item(title), None)
                    .expect("item");
            }
            app.store.add_dependency(board, "S-1", "S-2").unwrap();
            for status in [Ready, InProgress] {
                app.store.move_item(board, "S-1", status).expect("move");
                if status == from {
                    break;
                }
            }
            app.store.move_item(board, "S-1", to).expect("move back");
            app.last_move = Some(UndoMove {
                key: "S-1".to_string(),
                from,
                to,
            });
            let item = app.store.get_item(board, "S-1").unwrap().unwrap();
            let before = app.store.events_for_item(item.id).unwrap().len();

            app.handle_key(KeyCode::Char('z'), KeyModifiers::CONTROL);

            assert!(!app.view.status_is_error, "{}", app.view.status);
            let events = app.store.events_for_item(item.id).unwrap();
            let [undone] = &events[before..] else {
                panic!("one event: {:?}", &events[before..]);
            };
            assert_eq!(undone.kind, "move_undone");
            assert_eq!(undone.from_status, Some(to));
            assert_eq!(undone.to_status, Some(from));
            assert_eq!(undone.note, None);
        }
    }

    #[test]
    fn uppercase_a_archives_marked_items() {
        let mut app = test_app();
        app.store
            .create_item(app.board.id, &sample_new_item("archive me"), None)
            .expect("item");
        app.view.items = app
            .store
            .list_items(
                app.board.id,
                ItemFilter {
                    status: None,
                    sprint: SprintFilter::All,
                    include_archived: false,
                },
            )
            .expect("items");
        app.view.sprint_view = SprintView::All;
        app.view.selected_col = 0;

        app.handle_key(KeyCode::Char(' '), KeyModifiers::NONE);
        assert_eq!(app.view.marked.len(), 1);
        app.handle_key(KeyCode::Char('A'), KeyModifiers::NONE);

        let item = app
            .store
            .get_item(app.board.id, "S-1")
            .expect("get")
            .expect("item");
        assert!(item.archived_at.is_some());
        assert!(app.view.marked.is_empty());
    }

    #[test]
    fn archiving_active_items_asks_for_confirmation() {
        let mut app = test_app();
        app.store
            .create_item(app.board.id, &sample_new_item("active"), None)
            .expect("item");
        for status in [Status::Ready, Status::InProgress, Status::Review] {
            app.store
                .move_item(app.board.id, "S-1", status)
                .expect("move");
        }
        load_all_items(&mut app);
        app.view.selected_col = 4; // Review
        app.view.selected_row = 0;

        app.handle_key(KeyCode::Char(' '), KeyModifiers::NONE);
        app.handle_key(KeyCode::Char('A'), KeyModifiers::NONE);

        let pending = app.view.pending_archive.clone().expect("confirmation");
        assert_eq!(pending.keys, vec!["S-1".to_string()]);
        assert_eq!(pending.active, vec![("S-1".to_string(), Status::Review)]);
        let item = app.store.get_item(app.board.id, "S-1").unwrap().unwrap();
        assert!(item.archived_at.is_none());

        // Cancelling keeps the marks so the user can pick another action.
        app.handle_key(KeyCode::Char('n'), KeyModifiers::NONE);
        assert!(app.view.pending_archive.is_none());
        assert!(app.view.marked.contains("S-1"));
        assert!(
            app.store
                .get_item(app.board.id, "S-1")
                .unwrap()
                .unwrap()
                .archived_at
                .is_none()
        );

        // Confirming archives the batch.
        app.handle_key(KeyCode::Char('A'), KeyModifiers::NONE);
        assert!(app.view.pending_archive.is_some());
        app.handle_key(KeyCode::Char('y'), KeyModifiers::NONE);
        assert!(app.view.pending_archive.is_none());
        assert!(
            app.store
                .get_item(app.board.id, "S-1")
                .unwrap()
                .unwrap()
                .archived_at
                .is_some()
        );
    }

    #[test]
    fn archived_column_lists_soft_archived_items() {
        let mut app = test_app();
        app.store
            .create_item(app.board.id, &sample_new_item("stash me"), None)
            .expect("item");
        app.store
            .archive_item(app.board.id, "S-1")
            .expect("archive");
        app.view.sprint_view = SprintView::All;
        app.view.toggle_archived();
        app.view.items = app
            .store
            .list_items(
                app.board.id,
                ItemFilter {
                    status: None,
                    sprint: SprintFilter::All,
                    include_archived: true,
                },
            )
            .expect("items");

        let columns = app.view.columns();
        assert_eq!(columns.last(), Some(&BoardColumn::Archived));
        let archived = app.view.items_in_column(columns.len() - 1);
        assert_eq!(archived.len(), 1);
        assert_eq!(archived[0].key, "S-1");
        // The archived item leaves its workflow column.
        assert!(
            app.view
                .items_in_column(0)
                .iter()
                .all(|item| item.key != "S-1")
        );
    }

    #[test]
    fn uppercase_a_restores_marked_archived_items() {
        let mut app = test_app();
        app.store
            .create_item(app.board.id, &sample_new_item("restore me"), None)
            .expect("item");
        app.store
            .archive_item(app.board.id, "S-1")
            .expect("archive");
        app.view.sprint_view = SprintView::All;
        app.view.toggle_archived();
        app.view.items = app
            .store
            .list_items(
                app.board.id,
                ItemFilter {
                    status: None,
                    sprint: SprintFilter::All,
                    include_archived: true,
                },
            )
            .expect("items");
        app.view.selected_col = app.view.columns().len() - 1;
        app.view.selected_row = 0;

        // Frozen cards refuse workflow actions until restored.
        app.handle_key(KeyCode::Char('d'), KeyModifiers::NONE);
        assert!(app.view.status_is_error);

        app.handle_key(KeyCode::Char(' '), KeyModifiers::NONE);
        app.handle_key(KeyCode::Char('A'), KeyModifiers::NONE);

        let item = app
            .store
            .get_item(app.board.id, "S-1")
            .expect("get")
            .expect("item");
        assert!(item.archived_at.is_none());
        assert!(app.view.marked.is_empty());
    }

    #[test]
    fn ctrl_z_undoes_the_last_single_move() {
        let mut app = test_app();
        app.store
            .create_item(app.board.id, &sample_new_item("undo me"), None)
            .expect("item");
        app.view.items = app
            .store
            .list_items(
                app.board.id,
                ItemFilter {
                    status: None,
                    sprint: SprintFilter::All,
                    include_archived: false,
                },
            )
            .expect("items");
        app.view.sprint_view = SprintView::All;
        app.view.selected_col = 0;
        app.view.selected_row = 0;

        app.open_move_picker();
        let picker = app.view.move_picker.as_ref().expect("picker");
        let index = picker
            .options
            .iter()
            .position(|status| *status == Status::Ready)
            .expect("ready option");
        app.view.move_picker.as_mut().expect("picker").selected = index;
        app.handle_key(KeyCode::Enter, KeyModifiers::NONE);

        assert_eq!(
            app.store
                .get_item(app.board.id, "S-1")
                .expect("get")
                .expect("item")
                .status,
            Status::Ready
        );
        assert!(app.last_move.is_some());

        app.handle_key(KeyCode::Char('z'), KeyModifiers::CONTROL);

        assert_eq!(
            app.store
                .get_item(app.board.id, "S-1")
                .expect("get")
                .expect("item")
                .status,
            Status::Backlog
        );
        assert!(app.last_move.is_none());
    }

    #[test]
    fn restoring_an_item_from_a_closed_sprint_warns() {
        let mut app = test_app();
        let sprint = app.store.start_sprint(app.board.id, "s1", 7, None).unwrap();
        let item = app
            .store
            .create_item(app.board.id, &sample_new_item("archived"), Some(sprint.id))
            .unwrap();
        app.store
            .move_item(app.board.id, &item.key, Status::Ready)
            .unwrap();
        app.store.archive_item(app.board.id, &item.key).unwrap();
        app.store.close_sprint(app.board.id).unwrap();

        app.view.toggle_archived();
        app.view.items = app
            .store
            .list_items(
                app.board.id,
                ItemFilter {
                    status: None,
                    sprint: SprintFilter::All,
                    include_archived: true,
                },
            )
            .unwrap();
        app.view.selected_col = app.view.columns().len() - 1;
        app.view.selected_row = 0;

        app.handle_key(KeyCode::Char(' '), KeyModifiers::NONE);
        app.handle_key(KeyCode::Char('A'), KeyModifiers::NONE);

        assert!(app.view.status.contains("returned to the backlog"));
        let restored = app
            .store
            .get_item(app.board.id, &item.key)
            .unwrap()
            .unwrap();
        assert!(restored.archived_at.is_none());
        assert_eq!(restored.status, Status::Backlog);
        assert_eq!(restored.sprint_id, None);
    }
}
