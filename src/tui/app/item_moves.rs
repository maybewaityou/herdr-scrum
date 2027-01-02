//! Moving items: status moves, ranking, marks, batch moves, archiving and undo.

use super::App;
use super::forms::{BatchMovePicker, MovePicker, PendingArchive};
use super::view::{Place, ReadyPlace};
use crate::domain::{ChangeAction, Item, Place as RankPlace, Status, allowed_transitions};
use crate::herdr::Herdr;
use crate::service::auto_review;
use crate::service::dod::why_uncheckable;
use crate::service::finalize::why_unmergeable;
use crate::service::moves;
use crate::service::{
    ArchiveAction, ArchiveOutcome, ArchiveResult, LeftOpen, MoveOptions, MoveOutcome, Refusal,
    archive_items, move_many, move_one,
};
use crate::store::{ReorderTarget, StoreError};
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

        if self.is_joined() {
            let place = if down {
                RankPlace::After(neighbor_key)
            } else {
                RankPlace::Before(neighbor_key)
            };
            self.change_elsewhere(&item.key, |seen| ChangeAction::Rank {
                place,
                seen: seen.status,
            });
            return;
        }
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
                        .map(|warning| StatusText::in_board(&self.view, warning))
                        .collect();
                    message.push(StatusText::joined(&warnings, "; "));
                }
                message.push_left_open(&outcome.left_open);
                for notice in &outcome.review_notices {
                    message.push(self.notice(notice));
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
        let restoring: Vec<String> = keys
            .iter()
            .filter(|key| {
                self.view
                    .items
                    .iter()
                    .any(|item| &item.key == *key && item.archived_at.is_some())
            })
            .cloned()
            .collect();
        if active.is_empty() {
            self.apply_archive(keys, restoring);
        } else {
            self.view.pending_archive = Some(PendingArchive {
                keys,
                active,
                restoring,
            });
        }
    }

    pub(super) fn apply_archive(&mut self, keys: Vec<String>, restoring: Vec<String>) {
        if self.is_joined() {
            // The key has refused more than one.
            for key in &keys {
                self.change_elsewhere(key, |seen| match restoring.contains(key) {
                    true => ChangeAction::Unarchive { seen: seen.status },
                    false => ChangeAction::Archive { seen: seen.status },
                });
            }
            return;
        }
        let herdr = Herdr::new();
        let mut groups = [
            (ArchiveAction::Toggle, Vec::new()),
            (ArchiveAction::Archive, Vec::new()),
            (ArchiveAction::Restore, Vec::new()),
        ];
        for key in &keys {
            let archived = self
                .store
                .get_item(self.board.id, key)
                .ok()
                .flatten()
                .is_some_and(|item| item.archived_at.is_some());
            let restoring = restoring.contains(key);
            // Where the item is still as it was when the human chose, a toggle does what was
            // meant. One that changed meanwhile goes the way that was meant all the same.
            let group = match (archived, restoring) {
                (archived, restoring) if archived == restoring => &mut groups[0],
                (_, true) => &mut groups[2],
                (_, false) => &mut groups[1],
            };
            group.1.push(key.clone());
        }
        let mut results = Vec::new();
        let mut left_open = LeftOpen::default();
        for (action, subset) in groups {
            if subset.is_empty() {
                continue;
            }
            let outcome = archive_items(
                &herdr,
                &mut self.store,
                &self.board,
                &subset,
                action,
                &self.config,
            );
            let ArchiveOutcome {
                results: part,
                left_open: part_left_open,
            } = outcome;
            results.extend(part);
            left_open.append(part_left_open);
        }
        fn key_of(result: &ArchiveResult) -> &str {
            match result {
                ArchiveResult::Archived { item, .. } | ArchiveResult::Restored { item, .. } => {
                    item.key.as_str()
                }
                ArchiveResult::Failed { key, .. } => key.as_str(),
            }
        }
        results.sort_by_key(|result| {
            keys.iter()
                .position(|key| key == key_of(result))
                .unwrap_or(usize::MAX)
        });
        let ArchiveOutcome { results, left_open } = ArchiveOutcome { results, left_open };
        let mut archived = 0;
        let mut restored = 0;
        let mut restored_from_closed = 0;
        let mut failures = Vec::new();
        let mut unlink_failures = Vec::new();
        let mut failed = false;
        for result in results {
            match result {
                ArchiveResult::Archived { item, unlink_error } => {
                    self.view.marked.remove(&item.key);
                    archived += 1;
                    if let Some(error) = unlink_error {
                        let reason = self.explain(&anyhow::Error::new(error));
                        unlink_failures.push(status_text!(
                            "{} archived, but clearing its link failed: {}",
                            item.key,
                            reason
                        ));
                        failed = true;
                    }
                }
                ArchiveResult::Restored {
                    item,
                    from_closed_sprint,
                } => {
                    self.view.marked.remove(&item.key);
                    if from_closed_sprint {
                        restored_from_closed += 1;
                    }
                    restored += 1;
                }
                ArchiveResult::Failed {
                    key,
                    restoring,
                    error,
                } => {
                    failed = true;
                    let failure = match error {
                        StoreError::Dispatched { machine, .. } => {
                            let shown = self.view.display_name(&machine);
                            status_text!("{} dispatched to {}", key, shown)
                        }
                        error => {
                            let reason = self.explain(&anyhow::Error::new(error));
                            if restoring {
                                status_text!("restore {}: {}", key, reason)
                            } else {
                                status_text!("archive {}: {}", key, reason)
                            }
                        }
                    };
                    failures.push((key, failure));
                }
            }
        }
        let mut message = StatusText::default();
        // Failures and tabs that stay open come first: the status line is cut at
        // its end, and a reason that is cut does not help.
        match failures.as_slice() {
            [(_, failure)] => message.push(failure.clone()),
            [] => {}
            _ => {
                let keys: Vec<&str> = failures.iter().map(|(key, _)| key.as_str()).collect();
                message.push(status_text!("failed: {}", keys.join(", ")));
            }
        }
        for failure in unlink_failures {
            message.push(failure);
        }
        message.push_left_open(&left_open);
        if archived > 0 || (restored == 0 && !failed) {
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
        if failed {
            self.view.error(message);
        } else {
            self.view.info(message);
        }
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

    /// Whether `Ctrl-Z` brings back all that moving the single `item` to `target` changes.
    pub(super) fn can_undo_move(&self, item: &Item, target: Status) -> bool {
        if self.is_joined() {
            return false;
        }
        let (view, id) = (&self.view, &item.id);
        let accepts = item.status == Status::Review && target == Status::Done;
        // The link is gone, or the agent goes on with what it has been told.
        let has_agent = item.is_linked() || view.dispatches.contains_key(id);
        // What has been found out about the item in Review ends with the move.
        let is_judged = item.status == Status::Review
            && (view.reviews.contains_key(id)
                || view.checks.contains_key(id)
                || view.finalizes.contains_key(id));
        // One of those may start now, or leave the queue.
        let others_wait = !view.queued_starts.is_empty();
        let is_reviewed = target == Status::Review && auto_review::is_on(&self.config, &self.board);
        !(accepts || has_agent || is_judged || others_wait || is_reviewed)
    }

    pub(super) fn undo_last_move(&mut self) {
        if self.may_change_elsewhere() {
            self.view.error(status_text!(
                "a move on the board of another machine cannot be undone; move the item back instead"
            ));
            return;
        }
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
            Ok(Some(item)) if item.archived_at.is_some() => self.view.error(status_text!(
                "{} is archived; restore it first (Space · A)",
                item.key
            )),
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
        if !self.view.marked.is_empty() && !self.is_joined() {
            self.open_batch_move_picker();
            return;
        }
        // On the board of another Machine, one marked item is moved as if it was selected.
        let marked = self.view.marked.iter().next();
        let marked = marked.and_then(|key| self.view.items.iter().find(|item| &item.key == key));
        let Some((key, from)) = marked
            .or_else(|| self.view.selected_item())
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

    /// Why accepting `item` would be refused before it even begins, as far as Git can say.
    fn why_not_done(&self, item: &Item) -> anyhow::Result<Option<Refusal>> {
        let (store, board) = (&self.store, &self.board);
        let refused = why_uncheckable(store, &self.config, board, item)?;
        let settings = self.config.finalize_for(&board.slug);
        if refused.is_some() || settings.agent.is_none() {
            return Ok(refused);
        }
        why_unmergeable(store, board, item, settings.base_branch.as_deref())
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
        } else if self.is_joined() {
            // What speaks against it is up to the Main Machine, which has the work.
            self.view.done_obstacle = None;
            self.view.pending_done = Some(item.key);
            self.view.done_scroll.set(0);
        } else if !self.show_merge(&item) {
            // What cannot be read here is an error once the human has accepted.
            let obstacle = self.why_not_done(&item).ok().flatten();
            self.view.done_obstacle = obstacle.map(|refusal| self.explain(&refusal.into()));
            self.view.pending_done = Some(item.key);
            self.view.done_scroll.set(0);
        }
    }
}

#[cfg(test)]
mod tests {
    use std::process::Command;

    use crossterm::event::{KeyCode, KeyModifiers};

    use ratatui::Terminal;
    use ratatui::backend::TestBackend;

    use crate::config::Config;
    use crate::domain::Status;
    use crate::process;
    use crate::store::{ItemFilter, NewQueuedStart, SprintFilter, Store, connect_to_sample_hub};
    use crate::tui::app::App;
    use crate::tui::app::item_moves::UndoMove;
    use crate::tui::app::test_support::*;
    use crate::tui::app::view::{BoardColumn, SprintView};
    use crate::tui::ui::{self, in_chinese};

    /// A click asks before the others.
    #[test]
    fn a_move_can_be_undone_if_nothing_else_depends_on_it() {
        let mut app = test_app();
        let board = app.board.id;
        let item = app.store.create_item(board, &sample_new_item("work"), None);
        let mut item = item.expect("item");
        for (from, to, can_undo) in [
            (Status::Backlog, Status::Ready, true),
            (Status::Ready, Status::InProgress, true),
            (Status::InProgress, Status::Review, true),
            (Status::Review, Status::InProgress, true),
            (Status::Review, Status::Done, false),
            (Status::Done, Status::Review, true),
        ] {
            item.status = from;
            assert_eq!(app.can_undo_move(&item, to), can_undo, "{from} -> {to}");
        }

        item.status = Status::InProgress;
        let mut linked = item.clone();
        linked.agent_name = Some("dev".to_string());
        assert!(!app.can_undo_move(&linked, Status::Ready));

        app.config = toml::from_str("[review]\nauto = true").expect("settings");
        assert!(!app.can_undo_move(&item, Status::Review));
        assert!(app.can_undo_move(&item, Status::Ready));

        // It may start as soon as there is room.
        let queued = app.store.create_item(board, &sample_new_item("next"), None);
        let key = queued.expect("item").key;
        app.store
            .move_item(board, &key, Status::Ready)
            .expect("move");
        let start = NewQueuedStart {
            agent: "codex",
            agent_args: None,
            limit: None,
        };
        let queued = app.store.queue_starts(board, &[key], start);
        queued.expect("queue");
        app.reload();
        assert!(!app.can_undo_move(&item, Status::Ready));
    }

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
        // What is in the Base Branch already needs no worktree.
        git(&["-C", "demo", "branch", "scrum/demo/s-1"]);
        assert!(dialog(&mut app).contains(as_always));
        git(&["-C", "demo", "switch", "-q", "scrum/demo/s-1"]);
        git(&["-C", "demo", "commit", "-q", "--allow-empty", "-m", "two"]);
        git(&["-C", "demo", "switch", "-q", "main"]);
        let english = dialog(&mut app);
        let expected = "S-1cannotbechecked:itsbranchhasnoworktreehere;openitagainwith";
        let expected = format!("{expected}{command}");
        assert!(english.contains(&expected), "{english}");
        assert!(!english.contains(as_always), "{english}");
        let chinese = in_chinese(|| dialog(&mut app));
        let expected =
            format!("无法校验S-1：它的分支在这里没有worktree；用这条命令开回来：{command}");
        assert!(chinese.contains(&expected), "{chinese}");

        // Without checks as well, if the item is to be merged.
        app.config = toml::from_str("workspace_mode = \"worktree\"").expect("settings");
        assert!(!dialog(&mut app).contains(&command));
        app.config.finalize.agent = Some("claude".to_string());
        // Nobody knows yet whose work that is.
        let english = dialog(&mut app);
        let expected = "buttheboardhasnorecordofstartingtheitem";
        assert!(english.contains(expected), "{english}");
        assert!(
            english.contains("merge--no-edit'scrum/demo/s-1'`"),
            "{english}"
        );
        let base = |app: &mut App, base: &str| {
            let recorded = app.store.record_base_branch(app.board.id, "S-1", base);
            recorded.expect("as its start does");
            app.reload();
        };
        base(&mut app, "main");
        let english = dialog(&mut app);
        let expected = "S-1isnotmerged:scrum/demo/s-1hascommitsthatmainlacks";
        assert!(english.contains(expected), "{english}");
        assert!(english.contains(&command), "{english}");

        // The main checkout has the branch, so it has to let go of it first.
        git(&["-C", "demo", "switch", "-q", "scrum/demo/s-1"]);
        let main = repo.canonicalize().expect("the main checkout");
        let main = main.display();
        let repo_at = repo.display();
        let back = format!("git-C'{repo_at}'worktreeadd--force--'");
        let both = format!("`git-C'{main}'switch'main'&&{back}");
        let english = dialog(&mut app);
        let expected = format!("andischeckedoutin{main},whichtheboardhasnotcreated");
        assert!(english.contains(&expected), "{english}");
        assert!(english.contains(&both), "{english}");
        let chinese = in_chinese(|| dialog(&mut app));
        let expected = format!("再重新接受该工作项：{both}");
        assert!(chinese.contains(&expected), "{chinese}");

        // That branch is not the Base Branch, whoever says so.
        base(&mut app, "scrum/demo/s-1");
        let english = dialog(&mut app);
        let expected = "thebasebranchofS-1isnotknown:scrum/demo/s-1isitsownbranch";
        assert!(english.contains(expected), "{english}");
        let chinese = in_chinese(|| dialog(&mut app));
        assert!(chinese.contains("不知道S-1的基础分支"), "{chinese}");

        // Nobody can look into a repository that is not there.
        std::fs::rename(&repo, dir.path().join("away")).expect("unmount it");
        let english = dialog(&mut app);
        let expected = format!("S-1staysinReview:itsrepository{}isnotthere", repo.display());
        assert!(english.contains(&expected), "{english}");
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

    #[test]
    fn marks_act_even_when_the_selected_card_is_archived() {
        let mut app = test_app();
        app.store
            .create_item(app.board.id, &sample_new_item("marked"), None)
            .expect("item");
        app.store
            .create_item(app.board.id, &sample_new_item("archived"), None)
            .expect("item");
        app.store
            .move_item(app.board.id, "S-1", Status::Ready)
            .expect("ready");
        app.store
            .archive_item(app.board.id, "S-2")
            .expect("archive");
        app.view.show_archived = true;
        app.reload();
        app.select_item("S-1");
        app.handle_key(KeyCode::Char(' '), KeyModifiers::NONE);
        app.select_item("S-2");

        app.handle_key(KeyCode::Char('m'), KeyModifiers::NONE);
        let picker = app.view.batch_move.as_ref().expect("batch move");
        assert_eq!(picker.item_keys, ["S-1"]);
        assert!(!app.view.status_is_error, "{}", app.view.status);

        app.view.batch_move = None;
        app.view.clear_status();
        app.handle_key(KeyCode::Char('s'), KeyModifiers::NONE);
        let form = app.view.start_form.as_ref().expect("start form");
        assert_eq!(form.item_keys, ["S-1"]);
        assert!(!app.view.status_is_error, "{}", app.view.status);
    }

    #[test]
    fn the_move_picker_follows_the_item_as_it_is_now() {
        let mut app = test_app();
        app.store
            .create_item(app.board.id, &sample_new_item("work"), None)
            .expect("item");
        app.store
            .move_item(app.board.id, "S-1", Status::Ready)
            .expect("ready");
        load_all_items(&mut app);
        app.select_item("S-1");
        app.handle_key(KeyCode::Char('m'), KeyModifiers::NONE);
        assert_eq!(
            app.view.move_picker.as_ref().expect("picker").from,
            Status::Ready
        );

        // Another process blocks it while the picker is open.
        for status in [Status::InProgress, Status::Blocked] {
            app.store.move_item(app.board.id, "S-1", status).unwrap();
        }
        let picker = app.view.move_picker.as_mut().expect("picker");
        picker.selected = picker
            .options
            .iter()
            .position(|status| *status == Status::InProgress)
            .expect("move to In Progress");
        app.handle_key(KeyCode::Enter, KeyModifiers::NONE);

        let form = app.view.note_form.as_ref().expect("unblock note");
        assert_eq!(form.action, crate::tui::app::forms::NoteAction::Unblock);
        let item = app.store.get_item(app.board.id, "S-1").unwrap().unwrap();
        assert_eq!(item.status, Status::Blocked, "it waits for the note");

        // Another process archives it while the picker is open.
        let mut app = test_app();
        app.store
            .create_item(app.board.id, &sample_new_item("work"), None)
            .expect("item");
        app.store
            .move_item(app.board.id, "S-1", Status::Ready)
            .expect("ready");
        load_all_items(&mut app);
        app.select_item("S-1");
        app.handle_key(KeyCode::Char('m'), KeyModifiers::NONE);
        app.store.archive_item(app.board.id, "S-1").unwrap();
        let picker = app.view.move_picker.as_mut().expect("picker");
        picker.selected = picker
            .options
            .iter()
            .position(|status| *status == Status::Backlog)
            .expect("move to Backlog");
        app.handle_key(KeyCode::Enter, KeyModifiers::NONE);

        assert!(app.view.status_is_error, "{}", app.view.status);
        assert!(app.view.status.contains("archived"), "{}", app.view.status);
        let item = app.store.get_item(app.board.id, "S-1").unwrap().unwrap();
        assert_eq!(item.status, Status::Ready, "an archived item is frozen");
        assert!(item.archived_at.is_some());

        // A move from a changed status can be undone to that status.
        let mut app = test_app();
        app.store
            .create_item(app.board.id, &sample_new_item("work"), None)
            .expect("item");
        app.store
            .move_item(app.board.id, "S-1", Status::Ready)
            .expect("ready");
        load_all_items(&mut app);
        app.select_item("S-1");
        app.handle_key(KeyCode::Char('m'), KeyModifiers::NONE);
        for status in [Status::InProgress, Status::Review] {
            app.store.move_item(app.board.id, "S-1", status).unwrap();
        }
        let picker = app.view.move_picker.as_mut().expect("picker");
        picker.selected = picker
            .options
            .iter()
            .position(|status| *status == Status::InProgress)
            .expect("move to In Progress");
        app.handle_key(KeyCode::Enter, KeyModifiers::NONE);
        assert_eq!(
            app.store
                .get_item(app.board.id, "S-1")
                .unwrap()
                .unwrap()
                .status,
            Status::InProgress
        );
        app.handle_key(KeyCode::Char('z'), KeyModifiers::CONTROL);
        assert_eq!(
            app.store
                .get_item(app.board.id, "S-1")
                .unwrap()
                .unwrap()
                .status,
            Status::Review
        );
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

    /// Three backlog items, the middle one at `mini`; all three marked.
    fn batch_with_a_dispatched_middle() -> App {
        let mut app = test_app();
        app.store
            .create_item(app.board.id, &sample_new_item("first"), None)
            .expect("item");
        let board = app.board.clone();
        let refused = crate::store::dispatched_to_mini(&mut app.store, &board).key;
        assert_eq!(refused, "S-2");
        app.store
            .create_item(app.board.id, &sample_new_item("third"), None)
            .expect("item");
        load_all_items(&mut app);
        app.view.sprint_view = SprintView::All;
        for key in ["S-1", "S-2", "S-3"] {
            app.view.marked.insert(key.to_string());
        }
        app
    }

    fn is_archived(app: &App, key: &str) -> bool {
        app.store
            .get_item(app.board.id, key)
            .expect("get")
            .expect("item")
            .archived_at
            .is_some()
    }

    /// The status row of the board as it is rendered at `width` columns.
    fn rendered_status(app: &App, width: u16) -> String {
        let backend = TestBackend::new(width, 30);
        let mut terminal = Terminal::new(backend).expect("terminal");
        let frame = terminal
            .draw(|frame| ui::draw(frame, &app.view))
            .expect("draw");
        let cells = frame.buffer.content.chunks(usize::from(width));
        let row = cells.into_iter().nth(1).expect("status row");
        row.iter().map(|cell| cell.symbol()).collect()
    }

    #[test]
    fn a_refused_item_does_not_stop_a_batch_archive() {
        let mut app = batch_with_a_dispatched_middle();
        app.handle_key(KeyCode::Char('A'), KeyModifiers::NONE);
        let pending = app.view.pending_archive.clone().expect("confirmation");
        assert_eq!(
            pending.keys,
            vec!["S-1".to_string(), "S-2".to_string(), "S-3".to_string()]
        );
        app.handle_key(KeyCode::Char('y'), KeyModifiers::NONE);

        assert!(is_archived(&app, "S-1"));
        assert!(!is_archived(&app, "S-2"));
        assert!(is_archived(&app, "S-3"));
        assert!(app.reload_requested);
        assert_eq!(
            app.view.marked.iter().cloned().collect::<Vec<_>>(),
            vec!["S-2".to_string()]
        );
        assert!(app.view.status_is_error, "{}", app.view.status);
        assert!(
            app.view.status.contains("S-2 dispatched to mini"),
            "{}",
            app.view.status
        );
        assert!(
            app.view.status.contains("archived 2 item(s)"),
            "{}",
            app.view.status
        );

        // The next `A` does not restore what was archived meanwhile.
        load_all_items(&mut app);
        app.reload_requested = false;
        app.handle_key(KeyCode::Char('A'), KeyModifiers::NONE);
        let pending = app.view.pending_archive.clone().expect("confirmation");
        assert_eq!(pending.keys, vec!["S-2".to_string()]);
        app.handle_key(KeyCode::Char('y'), KeyModifiers::NONE);
        assert!(is_archived(&app, "S-1"));
        assert!(is_archived(&app, "S-3"));
        assert!(!is_archived(&app, "S-2"));
        assert!(app.reload_requested);
    }

    /// A Shared Board in a Git repository where S-2 waits for S-1 in the Start Queue, to be
    /// dispatched to `air`, which has the alias `主机`. Moving S-1 to Done dispatches it there.
    fn with_a_queued_dispatch() -> (tempfile::TempDir, App) {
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

        let mut store = Store::open(&dir.path().join("scrum.db")).expect("store");
        let board = store
            .get_or_create_board("demo", "Demo", Some(&repo))
            .expect("board");
        connect_to_sample_hub(&mut store);
        store.share_board(board.id, "b_1").expect("share");
        store
            .create_item(board.id, &sample_new_item("first"), None)
            .expect("item");
        store
            .create_item(board.id, &sample_new_item("second"), None)
            .expect("item");
        for status in [Status::Ready, Status::InProgress, Status::Review] {
            store.move_item(board.id, "S-1", status).expect("move");
        }
        store
            .move_item(board.id, "S-2", Status::Ready)
            .expect("ready");
        store
            .assign_items(board.id, &["S-2".to_string()], Some("air"))
            .expect("assign");
        store
            .add_dependency(board.id, "S-2", "S-1")
            .expect("dependency");
        let queued = store.queue_starts(
            board.id,
            &["S-2".to_string()],
            NewQueuedStart {
                agent: "claude",
                agent_args: None,
                limit: None,
            },
        );
        queued.expect("queue");
        let config = "[machines.air]\nalias = \"主机\"\n";
        let config = toml::from_str(config).expect("config");
        let mut app = App::for_board(store, board, config);
        app.reload();
        app.view.sprint_view = SprintView::All;
        app.reload();
        (dir, app)
    }

    #[test]
    fn a_batch_move_shows_the_alias_of_the_machine_that_a_notice_dispatches_to() {
        let (_dir, mut app) = with_a_queued_dispatch();
        app.submit_batch_move(vec!["S-1".to_string()], Status::Done);
        let status = app.view.status.to_string();
        assert!(
            status.contains("S-2: its turn to be started; dispatched to 主机"),
            "{status}"
        );
        assert!(!status.contains("dispatched to air"), "{status}");
    }

    #[test]
    fn a_single_move_shows_the_alias_of_the_machine_that_a_notice_dispatches_to() {
        let (_dir, mut app) = with_a_queued_dispatch();
        app.select_item("S-1");
        app.view.move_picker = Some(super::super::forms::MovePicker {
            item_key: "S-1".to_string(),
            from: Status::InProgress,
            options: vec![Status::Done],
            selected: 0,
        });
        app.handle_key(KeyCode::Enter, KeyModifiers::NONE);
        let status = app.view.status.to_string();
        assert!(
            status.contains("S-2: its turn to be started; dispatched to 主机"),
            "{status}"
        );
        assert!(!status.contains("dispatched to air"), "{status}");
    }

    #[test]
    fn a_refused_archive_shows_the_alias_of_the_machine() {
        let mut app = batch_with_a_dispatched_middle();
        app.config = toml::from_str("[machines.mini]\nalias = \"M6 主机\"\n").expect("config");
        app.reload();
        app.handle_key(KeyCode::Char('A'), KeyModifiers::NONE);
        app.handle_key(KeyCode::Char('y'), KeyModifiers::NONE);
        let status = app.view.status.to_string();
        assert!(status.contains("S-2 dispatched to M6 主机"), "{status}");
        assert!(!status.contains("mini"), "{status}");
        ui::in_chinese(|| {
            let mut app = batch_with_a_dispatched_middle();
            app.config = toml::from_str("[machines.mini]\nalias = \"M6 主机\"\n").expect("config");
            app.reload();
            app.handle_key(KeyCode::Char('A'), KeyModifiers::NONE);
            app.handle_key(KeyCode::Char('y'), KeyModifiers::NONE);
            assert!(
                app.view.status.contains("S-2 已派发给机器 M6 主机"),
                "{}",
                app.view.status
            );
        });
    }

    #[test]
    fn a_refused_batch_archive_says_why_in_chinese() {
        let status = in_chinese(|| {
            let mut app = batch_with_a_dispatched_middle();
            app.handle_key(KeyCode::Char('A'), KeyModifiers::NONE);
            app.handle_key(KeyCode::Char('y'), KeyModifiers::NONE);
            app.view.status.to_string()
        });
        assert!(status.contains("已归档 2 个工作项"), "{status}");
        assert!(status.contains("S-2 已派发给机器 mini"), "{status}");
    }

    /// Three items dispatched to `mini` and one here, all marked.
    fn batch_with_three_dispatched() -> App {
        let mut app = test_app();
        let board = app.board.clone();
        for _ in 0..3 {
            crate::store::dispatched_to_mini(&mut app.store, &board);
        }
        app.store
            .create_item(board.id, &sample_new_item("here"), None)
            .expect("item");
        load_all_items(&mut app);
        app.view.sprint_view = SprintView::All;
        for key in ["S-1", "S-2", "S-3", "S-4"] {
            app.view.marked.insert(key.to_string());
        }
        app
    }

    #[test]
    fn several_refused_items_in_a_batch_archive_are_named_by_key() {
        let mut app = batch_with_three_dispatched();
        app.handle_key(KeyCode::Char('A'), KeyModifiers::NONE);
        app.handle_key(KeyCode::Char('y'), KeyModifiers::NONE);

        assert!(is_archived(&app, "S-4"));
        assert_eq!(
            app.view.status,
            "failed: S-1, S-2, S-3 · archived 1 item(s)"
        );
        let rendered = rendered_status(&app, 80);
        for key in ["S-1", "S-2", "S-3"] {
            assert!(rendered.contains(key), "{key}: {rendered}");
        }
    }

    #[test]
    fn several_refused_items_in_a_batch_archive_are_named_by_key_in_chinese() {
        let status = in_chinese(|| {
            let mut app = batch_with_three_dispatched();
            app.handle_key(KeyCode::Char('A'), KeyModifiers::NONE);
            app.handle_key(KeyCode::Char('y'), KeyModifiers::NONE);
            app.view.status.to_string()
        });
        assert_eq!(status, "失败：S-1, S-2, S-3 · 已归档 1 个工作项");
    }

    /// An app whose database refuses to clear the link of the item S-1.
    fn app_with_refused_unlink() -> (tempfile::TempDir, App) {
        let dir = tempfile::tempdir().expect("dir");
        let path = dir.path().join("scrum.db");
        let mut store = Store::open(&path).expect("store");
        let board = store
            .get_or_create_board("demo", "Demo", None)
            .expect("board");
        let mut new = sample_new_item("linked");
        new.agent_name = Some("dev".to_string());
        store.create_item(board.id, &new, None).expect("item");
        rusqlite::Connection::open(&path)
            .expect("database")
            .execute_batch(
                "CREATE TRIGGER refuse_unlink BEFORE UPDATE OF workspace_id ON item
                 BEGIN SELECT RAISE(ABORT, 'unlink refused'); END",
            )
            .expect("trigger");
        let mut app = App::for_board(store, board, Config::default());
        load_all_items(&mut app);
        app.view.sprint_view = SprintView::All;
        app.view.marked.insert("S-1".to_string());
        (dir, app)
    }

    #[test]
    fn a_link_that_stays_after_archiving_is_reported() {
        let (_dir, mut app) = app_with_refused_unlink();
        app.handle_key(KeyCode::Char('A'), KeyModifiers::NONE);

        assert!(is_archived(&app, "S-1"));
        assert!(app.view.status_is_error, "{}", app.view.status);
        assert!(
            app.view
                .status
                .contains("S-1 archived, but clearing its link failed:"),
            "{}",
            app.view.status
        );
        assert!(
            app.view.status.contains("unlink refused"),
            "{}",
            app.view.status
        );
        assert!(
            app.view.status.contains("archived 1 item(s)"),
            "{}",
            app.view.status
        );
    }

    #[test]
    fn a_link_that_stays_after_archiving_is_reported_in_chinese() {
        let status = in_chinese(|| {
            let (_dir, mut app) = app_with_refused_unlink();
            app.handle_key(KeyCode::Char('A'), KeyModifiers::NONE);
            app.view.status.to_string()
        });
        assert!(status.contains("S-1 已归档，但清除关联失败："), "{status}");
    }

    /// Three items In Progress: S-1 with its tab in the Herdr session `work`, S-2
    /// dispatched to `mini`, S-3 here. All three are marked.
    #[test]
    fn a_refused_batch_archive_keeps_the_failure_and_the_left_open_tab_visible() {
        let run = || {
            let dir = tempfile::tempdir().expect("dir");
            let socket = dir.path().join("sessions/work/herdr.sock");
            std::fs::create_dir_all(socket.parent().expect("dir")).expect("mkdir");
            let _listener = std::os::unix::net::UnixListener::bind(&socket).expect("listen");
            let socket = socket.to_string_lossy().into_owned();
            let mut app = test_app();
            let first = app
                .store
                .create_item(app.board.id, &sample_new_item("first"), None)
                .expect("item");
            app.store
                .move_item(app.board.id, "S-1", Status::Ready)
                .expect("ready");
            app.store
                .start_item_link(app.board.id, "S-1", "w7", "w7:p3", Some("w7:t3"), "dev")
                .expect("start");
            crate::store::link_in_session(&app.store, first.id, Some(&socket));
            let board = app.board.clone();
            assert_eq!(
                crate::store::dispatched_to_mini(&mut app.store, &board).key,
                "S-2"
            );
            app.store
                .create_item(app.board.id, &sample_new_item("third"), None)
                .expect("item");
            for status in [Status::Ready, Status::InProgress] {
                app.store
                    .move_item(app.board.id, "S-3", status)
                    .expect("move");
            }
            load_all_items(&mut app);
            app.view.sprint_view = SprintView::All;
            for key in ["S-1", "S-2", "S-3"] {
                app.view.marked.insert(key.to_string());
            }

            app.handle_key(KeyCode::Char('A'), KeyModifiers::NONE);
            let pending = app.view.pending_archive.clone().expect("confirmation");
            assert_eq!(
                pending.keys,
                vec!["S-1".to_string(), "S-2".to_string(), "S-3".to_string()]
            );
            app.handle_key(KeyCode::Char('y'), KeyModifiers::NONE);

            assert!(is_archived(&app, "S-1"));
            assert!(!is_archived(&app, "S-2"));
            assert!(is_archived(&app, "S-3"));
            assert!(app.reload_requested);
            assert!(app.view.status_is_error, "{}", app.view.status);
            assert_eq!(
                app.view.marked.iter().cloned().collect::<Vec<_>>(),
                vec!["S-2".to_string()]
            );
            (rendered_status(&app, 80), rendered_status(&app, 100))
        };

        let (rendered80, rendered100) = run();
        for (width, rendered) in [(80, &rendered80), (100, &rendered100)] {
            assert!(
                rendered.contains("S-2 dispatched to mini"),
                "{width}: {rendered}"
            );
            assert!(
                rendered.contains("the tab of S-1 stays open in the Herdr session work"),
                "{width}: {rendered}"
            );
        }
        assert!(
            !rendered80.contains("archived 2 item(s)"),
            "the counts give way to the reason and the tab: {rendered80}"
        );
        assert!(rendered100.contains("archived 2 item(s)"), "{rendered100}");

        let (chinese80, chinese100) = ui::in_chinese(run);
        for (width, rendered) in [(80, &chinese80), (100, &chinese100)] {
            let rendered = rendered.replace(' ', "");
            assert!(
                rendered.contains("S-2已派发给机器mini"),
                "{width}: {rendered}"
            );
            assert!(
                rendered.contains("S-1的标签页留在Herdr会话work里，没有关闭"),
                "{width}: {rendered}"
            );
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
    fn confirming_an_archive_keeps_an_item_archived_meanwhile() {
        let mut app = test_app();
        app.store
            .create_item(app.board.id, &sample_new_item("work"), None)
            .expect("item");
        app.store
            .move_item(app.board.id, "S-1", Status::Ready)
            .expect("ready");
        load_all_items(&mut app);
        app.select_item("S-1");
        app.handle_key(KeyCode::Char(' '), KeyModifiers::NONE);
        app.handle_key(KeyCode::Char('A'), KeyModifiers::NONE);
        let pending = app.view.pending_archive.clone().expect("confirmation");
        assert_eq!(pending.keys, ["S-1"]);

        // Another process archives the item while the question is open.
        app.store
            .archive_item(app.board.id, "S-1")
            .expect("archive");
        app.reload();
        app.handle_key(KeyCode::Char('y'), KeyModifiers::NONE);

        let item = app.store.get_item(app.board.id, "S-1").unwrap().unwrap();
        assert!(item.archived_at.is_some(), "it stays archived");
        assert!(!app.view.status.contains("restored"), "{}", app.view.status);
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
    fn ctrl_z_leaves_an_archived_item_alone() {
        let mut app = test_app();
        app.store
            .create_item(app.board.id, &sample_new_item("undo me"), None)
            .expect("item");
        load_all_items(&mut app);
        app.view.sprint_view = SprintView::All;
        app.select_item("S-1");
        app.open_move_picker();
        let picker = app.view.move_picker.as_mut().expect("picker");
        picker.selected = picker
            .options
            .iter()
            .position(|status| *status == Status::Ready)
            .expect("Ready");
        app.handle_key(KeyCode::Enter, KeyModifiers::NONE);
        assert!(app.last_move.is_some());

        app.store
            .archive_item(app.board.id, "S-1")
            .expect("archive");
        app.handle_key(KeyCode::Char('z'), KeyModifiers::CONTROL);

        let item = app.store.get_item(app.board.id, "S-1").unwrap().unwrap();
        assert!(item.archived_at.is_some());
        assert_eq!(item.status, Status::Ready);
        assert!(app.view.status.contains("archived"), "{}", app.view.status);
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
