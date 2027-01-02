//! The board of another Machine in this window (ADR 0005).
//!
//! The store and the board of its [`App`] are the copy, so that everything is shown from it.
//! Nothing is changed in there, and a reload does nothing but read: the agents, the Merge Queue
//! and the sprint are up to the Main Machine. What the human may change all the same goes to that
//! one as a request, see [`super::change_elsewhere`].

use std::collections::HashMap;

use super::App;
use super::view::{JoinedView, Modal};
use crate::domain::{Board, JoinedBoard};
use crate::service::CopyHere;
use crate::service::focus::Nowhere;
use crate::service::focus_elsewhere::{self, Asking, SeenOn};
use crate::service::joined_boards::{
    self, CopyOnHand, CopyStamp, CopyTrouble, CopyWatch, MayChange, OpenedCopy, main_machine_link,
};
use crate::service::watch::has_run_lately;
use crate::service::{BoardOverview, joined_overview, live_connection};
use crate::store::{Store, StoreError};
use crate::tui::ui::{StatusText, status_text};

/// Where the copy on the screen comes from.
pub(super) struct Joined {
    /// The database of this computer.
    local: Store,
    /// The board of this computer in whose place the copy is shown.
    own: Board,
    joined: JoinedBoard,
    /// Keeps new copies coming while the board is on the screen.
    watch: Option<CopyWatch>,
    /// What the files were like when they were last read.
    stamp: Option<CopyStamp>,
    copy: Option<OpenedAt>,
    /// Why the one in the file cannot be shown.
    trouble: Option<CopyTrouble>,
    /// Whether this computer may change the board, as the copy says or as the Main Machine has
    /// said since.
    may_change: MayChange,
}

impl Joined {
    /// What it takes to ask the Main Machine for a change: the database of this computer, and the
    /// board.
    pub(super) fn local_and_board(&mut self) -> (&mut Store, &JoinedBoard) {
        (&mut self.local, &self.joined)
    }

    pub(super) fn board(&self) -> &JoinedBoard {
        &self.joined
    }

    /// What this computer has of the board that is on the screen as a Board Copy.
    pub(super) fn copy_here(&mut self) -> CopyHere<'_> {
        CopyHere {
            local: &mut self.local,
            joined: &self.joined,
        }
    }
}

type OpenedAt = jiff::Timestamp;

/// The copies of joined boards that are not on the screen, for their numbers in the list, by
/// the id of the board of this computer.
#[derive(Default)]
pub(super) struct ListedCopies(HashMap<i64, ListedCopy>);

struct ListedCopy {
    stamp: CopyStamp,
    opened: Result<Option<OpenedCopy>, String>,
}

impl ListedCopies {
    /// Opens the copy only if it is another one than the last time.
    fn overview(
        &mut self,
        local: &Store,
        config: &crate::config::Config,
        own: Board,
        joined: JoinedBoard,
    ) -> Result<BoardOverview, StoreError> {
        let stamp = joined_boards::stamp(local, &joined);
        if self.0.get(&own.id).is_none_or(|copy| copy.stamp != stamp) {
            let opened = joined_boards::open_copy(local, &joined);
            let opened = opened.map_err(|error| format!("{error:#}"));
            self.0.insert(own.id, ListedCopy { stamp, opened });
        }
        let copy = match &self.0[&own.id].opened {
            Ok(copy) => Ok(copy.as_ref().map(OpenedCopy::on_hand)),
            Err(error) => Err(error.clone()),
        };
        joined_overview(local, config, own, joined, copy)
    }
}

impl App {
    /// The database of this computer. A copy only has the one board.
    pub(super) fn local(&self) -> &Store {
        self.joined.as_ref().map_or(&self.store, |it| &it.local)
    }

    /// The board of this computer: the one on the screen, or the one in whose place that is.
    pub fn own_board(&self) -> &Board {
        self.joined.as_ref().map_or(&self.board, |it| &it.own)
    }

    /// Whether this is the board of another Machine.
    pub fn is_joined(&self) -> bool {
        self.joined.is_some()
    }

    /// Ask the Machine that an agent is on to show it, see [`focus_elsewhere::ask`].
    pub(super) fn ask_to_focus(&mut self, nowhere: Nowhere) -> anyhow::Result<Asking> {
        match self.joined.as_deref_mut() {
            Some(it) => {
                let seen_on = SeenOn::Copy(&it.joined);
                focus_elsewhere::ask(&mut it.local, seen_on, nowhere)
            }
            None => {
                let seen_on = SeenOn::OwnBoard(&self.board);
                focus_elsewhere::ask(&mut self.store, seen_on, nowhere)
            }
        }
    }

    /// This computer has another board in place of the one that the human goes back to.
    pub(super) fn set_own_board(&mut self, board: Board) {
        match &mut self.joined {
            Some(joined) => joined.own = board,
            None => {
                self.view.board_name = board.name.clone();
                self.board = board;
            }
        }
    }

    /// The human goes to another board, so this one needs no new copies.
    pub(super) fn stop_watching(&mut self) {
        if let Some(joined) = &mut self.joined {
            joined.watch = None;
        }
    }

    /// Whether there is another copy than the one on the screen, or news about it.
    pub(super) fn has_new_copy(&self) -> bool {
        self.joined.as_ref().is_some_and(|it| {
            it.stamp.as_ref() != Some(&joined_boards::stamp(&it.local, &it.joined))
        })
    }

    /// Show the board that this computer has joined in place of its own one, from the newest
    /// copy here, or its own one again once it has left that. Returns what went wrong.
    pub(super) fn follow_joined(&mut self) -> Option<StatusText> {
        let joined = match self.local().joined_board(self.own_board().id) {
            Ok(joined) => joined,
            Err(error) => return Some(status_text!("boards: {}", error)),
        };
        let Some(joined) = joined else {
            if let Some(before) = self.joined.take() {
                let own = Self::for_board(before.local, before.own, self.config.clone());
                self.replace_in_place(own);
            }
            return None;
        };
        let is_shown = |it: &Joined| it.joined.hub_id == joined.hub_id;
        if !self.joined.as_deref().is_some_and(is_shown)
            && let Err(error) = self.show_joined(joined.clone())
        {
            return Some(status_text!("boards: {}", error));
        }
        let shown = self.joined.as_mut()?;
        shown.joined = joined;
        let mut problem = None;
        if shown.watch.is_none() {
            match joined_boards::watch(&shown.local, &shown.joined) {
                Ok(watch) => shown.watch = Some(watch),
                Err(error) => {
                    problem = Some(status_text!("this board will not be updated: {}", error));
                }
            }
        }
        self.read_copy();
        self.view.joined = self.joined_view();
        problem
    }

    /// Like `replace_board`, but to the human it is still the same board, so what was said
    /// about it stays.
    fn replace_in_place(&mut self, next: Self) -> Self {
        let mut before = self.replace_board(next);
        self.has_arrived = before.has_arrived;
        self.waiting_reports = std::mem::take(&mut before.waiting_reports);
        self.view.status = std::mem::take(&mut before.view.status);
        self.view.status_is_error = before.view.status_is_error;
        before
    }

    /// Begin with a joined board. It is empty until its copy has been read.
    fn show_joined(&mut self, joined: JoinedBoard) -> Result<(), StoreError> {
        let next = |own: &Board| {
            let empty = Store::open_in_memory()?;
            Ok::<_, StoreError>(Self::for_board(empty, own.clone(), self.config.clone()))
        };
        let next = next(self.own_board())?;
        let mut before = self.replace_in_place(next);
        let (local, own) = match before.joined.take() {
            Some(before) => (before.local, before.own),
            None => (before.store, before.board),
        };
        self.view.board_name = joined.slug.clone();
        self.joined = Some(Box::new(Joined {
            local,
            own,
            joined,
            watch: None,
            stamp: None,
            copy: None,
            trouble: None,
            may_change: MayChange::No,
        }));
        Ok(())
    }

    /// Take the copy that is here, if it is another one than on the screen. If it cannot be
    /// used, that one stays.
    fn read_copy(&mut self) {
        let Some(joined) = &mut self.joined else {
            return;
        };
        // First, because the next copy may come while this one is read.
        let stamp = joined_boards::stamp(&joined.local, &joined.joined);
        if joined.stamp.as_ref() != Some(&stamp) {
            joined.stamp = Some(stamp);
            joined.trouble = None;
            match joined_boards::open_copy(&joined.local, &joined.joined) {
                Ok(Some(copy)) => {
                    // The same copy again knows no more than the Main Machine has said since.
                    if joined.copy != Some(copy.made_at) {
                        joined.may_change = copy.may_change;
                    }
                    joined.copy = Some(copy.made_at);
                    self.view.board_name = copy.board.name.clone();
                    self.store = copy.store;
                    self.board = copy.board;
                }
                Ok(None) => {}
                Err(error) => {
                    let known = error.downcast_ref().cloned();
                    let other = || CopyTrouble::Other(format!("{error:#}"));
                    joined.trouble = Some(known.unwrap_or_else(other));
                }
            }
        }
        // Who is Offline changes without a new copy. At worst the cards do not know it.
        if joined.copy.is_some()
            && let Ok(Some(link)) = main_machine_link(&joined.local, &joined.joined)
        {
            let _ = self.store.show_machines(&link);
        }
    }

    fn joined_view(&self) -> Option<JoinedView> {
        let it = self.joined.as_ref()?;
        let trouble = it.trouble.clone();
        Some(JoinedView {
            main_machine: it.joined.main_machine.clone(),
            made_at: it.copy,
            trouble: trouble.or_else(|| joined_boards::trouble(&it.local, &it.joined)),
            live: live_connection::status(&it.local),
            timer_runs: has_run_lately(&it.local),
            hub: it.local.hub().ok().flatten(),
            may_change: it.may_change,
        })
    }

    /// The Main Machine takes no changes from here, whatever the copy says. Another copy may say
    /// that it does again.
    pub(super) fn turn_down_changes(&mut self, now: MayChange) {
        if let Some(joined) = &mut self.joined {
            joined.may_change = now;
        }
        self.view.joined = self.joined_view();
    }

    /// The numbers of a board of this computer, or of the one that is shown in its place.
    pub(super) fn overview(&mut self, own: Board) -> Result<BoardOverview, StoreError> {
        let Some(joined) = self.local().joined_board(own.id)? else {
            return crate::service::board_overview(self.local(), &self.config, own);
        };
        let local = self.joined.as_ref().map_or(&self.store, |it| &it.local);
        match &self.joined {
            Some(shown) if shown.joined.hub_id == joined.hub_id => {
                let copy = shown.copy.map(|made_at| CopyOnHand {
                    store: &self.store,
                    board: &self.board,
                    made_at,
                });
                joined_overview(local, &self.config, own, joined, Ok(copy))
            }
            _ => self
                .listed_copies
                .overview(local, &self.config, own, joined),
        }
    }

    /// Refuse what would change the board of another Machine, and say where to do it. The
    /// overlay on top says that where it says everything else.
    pub(super) fn guard_on_main_machine(&mut self) -> bool {
        let Some(joined) = &self.joined else {
            return false;
        };
        let machine = self.view.display_name(&joined.joined.main_machine);
        let refused = match joined.may_change {
            MayChange::Yes => {
                status_text!("this can only be done on the main machine {}", machine)
            }
            MayChange::No => status_text!(
                "this board is read-only here; change it on its main machine {}",
                machine
            ),
            MayChange::MainIsTooOld => status_text!(
                "this board is read-only here; change it on its main machine {}, or update \
                 herdr-scrum there to do it from here",
                machine
            ),
        };
        self.refuse(refused);
        true
    }

    /// The same for the Machines: which one an item goes to, and how each of them is shown.
    pub(super) fn guard_machines_are_here(&mut self) -> bool {
        let Some(joined) = &self.joined else {
            return false;
        };
        let refused = status_text!(
            "items are assigned to machines, and aliases and colours are set, on the main machine {}",
            self.view.display_name(&joined.joined.main_machine)
        );
        self.refuse(refused);
        true
    }

    /// The same for what is about the agents and their work.
    pub(super) fn guard_work_is_here(&mut self) -> bool {
        let Some(joined) = &self.joined else {
            return false;
        };
        let refused = status_text!(
            "the agents of this board and their changes are on its main machine {}",
            self.view.display_name(&joined.joined.main_machine)
        );
        self.refuse(refused);
        true
    }

    fn refuse(&mut self, refused: StatusText) {
        let view = &mut self.view;
        match view.active_modal() {
            Some(Modal::SprintReview) => {
                if let Some(review) = view.sprint_review.as_mut() {
                    review.show_message(refused);
                } else {
                    view.error(refused);
                }
            }
            Some(Modal::Retro) => {
                if let Some(retro) = view.retro.as_mut() {
                    retro.show_message(refused);
                } else {
                    view.error(refused);
                }
            }
            Some(Modal::Standup) => {
                if let Some(standup) = view.standup.as_mut() {
                    standup.show_message(refused);
                } else {
                    view.error(refused);
                }
            }
            modal => {
                let message = match modal {
                    Some(Modal::FollowUps) => {
                        view.follow_up_list.as_mut().map(|it| &mut it.message)
                    }
                    _ => None,
                };
                match message {
                    Some(message) => *message = Some(refused),
                    None => view.error(refused),
                }
            }
        }
    }
}
