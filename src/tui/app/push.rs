//! What is merged and not pushed yet, on the board: how much that is, the question whether to push
//! it, and what comes of it.
//!
//! Git and the remote can take long, so nothing here waits for them. What only reads runs in a
//! thread and ends with the board. The push has a process of its own, see [`push_apart`].

use std::cell::{Cell, RefCell};
use std::collections::BTreeMap;
use std::mem;
use std::rc::Rc;
use std::thread::{self, JoinHandle};

use crossterm::event::KeyCode;
use jiff::Timestamp;
use ratatui::text::Line;

use super::App;
use super::keymap::KeyAction;
use super::view::scroll_by;
use crate::service::push::{Asked, Confirmed, PushPlan, ask_remote};
use crate::service::push_apart::{self, BoardPush, Outcome, Said};
use crate::service::unpushed::{Look, Looked, Unpushed};
use crate::tui::ui::{self, StatusText, status_text};

/// What is under way in the background.
#[derive(Default)]
pub(super) struct Pushing {
    /// A look at where the Base Branch is, here and on the remote. There is one at a time, however
    /// often the board reloads.
    looking: Option<JoinHandle<Option<Look>>>,
    /// Somebody has asked for another one since it began.
    again: bool,
    /// What the last one has found.
    look: Option<Look>,
    /// The remote is being asked what it lacks.
    asking: Option<JoinHandle<anyhow::Result<Asked>>>,
}

/// The question whether to push, and what there is to know about a push.
#[derive(Debug, Clone)]
pub struct PushDialog {
    pub shows: PushShows,
    /// The button that Enter is for.
    pub field: PushField,
    /// The part of the text in which [`Self::scroll`] begins to count. A log can have any number.
    pub first: Cell<u64>,
    /// How far the text is scrolled down.
    pub scroll: Cell<u16>,
    /// A place in the scroll bar, and the last one there, to which the next frame goes.
    pub goes_to: Cell<Option<(u16, u16)>>,
    /// How many lines of the text the last frame had room for.
    pub page: Cell<u16>,
    /// What the last frames have read of the text.
    pub read: RefCell<ReadParts>,
    /// When the question was made, so that a push that another window began after it can be told.
    opened_at: Timestamp,
}

/// Parts of a text in lines of at most `width` columns. The board draws often, and to break them
/// takes time.
#[derive(Debug, Clone, Default)]
pub struct ReadParts {
    pub width: usize,
    pub parts: BTreeMap<u64, Rc<[Line<'static>]>>,
}

#[derive(Debug, Clone)]
pub enum PushShows {
    /// The remote has not said yet what it lacks.
    Asking,
    /// What a push would do.
    Plan(Box<PushPlan>),
    /// The last push goes on.
    UnderWay(Box<BoardPush>),
    /// A push that was under way has ended well.
    Pushed(Box<BoardPush>),
    Failed {
        /// `None` if it did not even come to the question.
        push: Option<Box<BoardPush>>,
        /// In the language of the board.
        why: String,
        /// What Git and the `pre-push` hook have written.
        said: Said,
    },
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum PushField {
    /// Leave it at that. This is always the one to begin with.
    Close,
    /// Push, or try it again.
    Go,
}

impl PushDialog {
    pub fn new(shows: PushShows) -> Self {
        Self {
            shows,
            field: PushField::Close,
            first: Cell::default(),
            scroll: Cell::default(),
            goes_to: Cell::default(),
            page: Cell::default(),
            read: RefCell::default(),
            opened_at: Timestamp::now(),
        }
    }

    /// How many parts its text has.
    pub fn parts(&self) -> u64 {
        match &self.shows {
            PushShows::Failed { said, .. } => said.parts().max(1),
            PushShows::Asking
            | PushShows::Plan(_)
            | PushShows::UnderWay(_)
            | PushShows::Pushed(_) => 1,
        }
    }

    fn go_to_start(&self) {
        self.first.set(0);
        self.scroll.set(0);
    }

    pub fn go_to_end(&self) {
        self.first.set(self.parts() - 1);
        // The next frame knows where that is.
        self.scroll.set(u16::MAX);
    }

    /// Turn so many pages of the text. The last line of one is also the first of the next.
    fn turn(&self, pages: i16) {
        let page = self.page.get().saturating_sub(1).max(1);
        let page = i16::try_from(page).unwrap_or(i16::MAX);
        scroll_by(&self.scroll, pages * page);
    }

    /// Whether there is anything to do but to close it.
    pub fn has_choice(&self) -> bool {
        match &self.shows {
            PushShows::Plan(plan) => plan.unpushed.commits > 0,
            PushShows::Failed { .. } => true,
            PushShows::Asking | PushShows::UnderWay(_) | PushShows::Pushed(_) => false,
        }
    }
}

impl App {
    /// Bring up to date what the board says about pushes, as far as this computer knows it.
    pub(super) fn refresh_push(&mut self) {
        // The repository of a joined board is at its Main Machine, and so is the human who pushes.
        if self.is_joined() {
            self.view.unpushed = Unpushed::default();
            self.view.push = None;
            return;
        }
        self.look_for_unpushed();
        self.follow_push();
    }

    /// Begin to look at what is merged and not on the remote.
    fn look_for_unpushed(&mut self) {
        if self.pushing.looking.is_some() {
            self.pushing.again = true;
            return;
        }
        let base = self.config.base_branch_for(&self.board.slug);
        let Some(looked) = Looked::of(&self.board, base) else {
            return;
        };
        let last = self.pushing.look.take();
        self.pushing.looking = Some(thread::spawn(move || looked.look(last)));
    }

    /// Take in what has come of all this by now. Returns whether there is anything new to show.
    pub fn poll_push(&mut self) -> bool {
        let has_looked = self.take_look();
        let has_answer = self.take_answer();
        // The database does not tell when it ends.
        let has_ended = is_under_way(&self.view.push) && self.follow_push();
        has_looked || has_answer || has_ended
    }

    fn take_look(&mut self) -> bool {
        let looking = &mut self.pushing.looking;
        let Some(finished) = looking.take_if(|thread| thread.is_finished()) else {
            return false;
        };
        self.pushing.look = finished.join().ok().flatten();
        let look = self.pushing.look.as_mut();
        // If the database cannot be read, the next reload says so.
        let unpushed = look.and_then(|look| look.unpushed(&self.store, &self.board).ok());
        let unpushed = unpushed.cloned().unwrap_or_default();
        let is_new = self.view.unpushed != unpushed;
        self.view.unpushed = unpushed;
        if mem::take(&mut self.pushing.again) {
            self.look_for_unpushed();
        }
        is_new
    }

    /// See how the last push goes on, which another window may have begun.
    fn follow_push(&mut self) -> bool {
        let mut last = push_apart::last(&self.store, &self.board);
        if last.is_none()
            && let Some(before) = self
                .view
                .push
                .as_ref()
                .filter(|_| is_under_way(&self.view.push))
        {
            // Another window has closed it already, but this one still shows it as under way.
            last = push_apart::following(&self.store, &self.board, &before.id);
        }
        // A push that has arrived leaves nothing to show.
        let has_arrived = |last: &BoardPush| matches!(last.outcome, Some(Outcome::Pushed { .. }));
        let shown = last.clone().filter(|last| !has_arrived(last));
        if self.view.push == shown {
            return false;
        }
        let before = mem::replace(&mut self.view.push, shown);
        let was_under_way = is_under_way(&before);
        // What has ended before this window knew of it is no news.
        if let Some(last) = last.filter(|last| was_under_way && last.outcome.is_some()) {
            self.end_push(&last);
        }
        true
    }

    /// Say what has become of a push.
    fn end_push(&mut self, push: &BoardPush) {
        let place = push.confirmed.place();
        let dialog = self.view.push_dialog.as_mut();
        let dialog = dialog.filter(|dialog| matches!(dialog.shows, PushShows::UnderWay(_)));
        match &push.outcome {
            Some(Outcome::Pushed { left, warnings }) => {
                if dialog.is_some() {
                    let shows = PushShows::Pushed(Box::new(push.clone()));
                    self.view.push_dialog = Some(PushDialog::new(shows));
                }
                // Until Git has looked again.
                self.view.unpushed = Unpushed::default();
                self.look_for_unpushed();
                let commits = ui::commit_count(push.confirmed.commits);
                let mut text = status_text!("pushed {} to {}", commits, place);
                if *left > 0 {
                    let left = ui::commit_count(*left);
                    text.push(status_text!(
                        "merged meanwhile and not pushed yet: {}",
                        left
                    ));
                }
                for warning in warnings {
                    text.push(StatusText::verbatim(warning));
                }
                self.report(text, false);
            }
            Some(Outcome::Failed(_)) if dialog.is_some() => {
                // It says why.
                self.view.push_dialog = Some(PushDialog::new(self.failed(push)));
                self.report(status_text!("the push to {} failed", place), true);
            }
            Some(Outcome::Failed(_)) => {
                let key = self.view.keymap.label(KeyAction::Push);
                let text = status_text!("the push to {} failed; press {} to see why", place, key);
                self.report(text, true);
            }
            None => {}
        }
        // The history of its items says so as well.
        self.reload_requested = true;
    }

    /// Everything that is known about a push that has failed.
    fn failed(&self, push: &BoardPush) -> PushShows {
        let why = match &push.outcome {
            Some(Outcome::Failed(why)) => self.explain(&why.error()),
            _ => String::new(),
        };
        PushShows::Failed {
            push: Some(Box::new(push.clone())),
            why,
            said: push_apart::said_of(&self.store, &self.board, &push.id),
        }
    }

    /// Show what can be pushed, or how the last push goes on, or why it has failed.
    pub(super) fn open_push(&mut self) {
        self.follow_push();
        let shows = match &self.view.push {
            Some(push) if push.outcome.is_none() => PushShows::UnderWay(Box::new(push.clone())),
            Some(push) => self.failed(push),
            None => {
                self.ask_what_to_push();
                PushShows::Asking
            }
        };
        self.view.push_dialog = Some(PushDialog::new(shows));
    }

    /// Ask the remote what it lacks. A question that is under way already is as good.
    fn ask_what_to_push(&mut self) {
        if self.pushing.asking.is_none() {
            let (config, board) = (self.config.clone(), self.board.clone());
            let ask = move || ask_remote(&config, &board);
            self.pushing.asking = Some(thread::spawn(ask));
        }
    }

    fn take_answer(&mut self) -> bool {
        let asking = &mut self.pushing.asking;
        let Some(finished) = asking.take_if(|thread| thread.is_finished()) else {
            return false;
        };
        let answer = finished
            .join()
            .unwrap_or_else(|_| Err(anyhow::anyhow!("the remote could not be asked")));
        // Git knows now where the branch is there.
        self.look_for_unpushed();
        let waits = |dialog: &PushDialog| matches!(dialog.shows, PushShows::Asking);
        if !self.view.push_dialog.as_ref().is_some_and(waits) {
            // The human has closed it, so nobody wants to know any more.
            return false;
        }
        let plan = answer.and_then(|asked| Ok(asked.plan(&self.store, &self.board)?));
        let shows = match plan {
            Ok(plan) => PushShows::Plan(Box::new(plan)),
            Err(error) => self.not_possible(&error),
        };
        self.view.push_dialog = Some(PushDialog::new(shows));
        true
    }

    fn not_possible(&self, error: &anyhow::Error) -> PushShows {
        PushShows::Failed {
            push: None,
            why: self.explain(error),
            said: Said::default(),
        }
    }

    pub(super) fn key_push(&mut self, code: KeyCode) {
        let quit = self.view.keymap.is_quit(code);
        let Some(dialog) = &mut self.view.push_dialog else {
            return;
        };
        let has_choice = dialog.has_choice();
        match code {
            _ if quit => self.close_push(),
            KeyCode::Esc | KeyCode::Char('n' | 'N') => self.close_push(),
            KeyCode::Enter if dialog.field == PushField::Close => self.close_push(),
            KeyCode::Enter => self.go_on_with_push(),
            KeyCode::Char('y' | 'Y') if matches!(dialog.shows, PushShows::Plan(_)) => {
                self.go_on_with_push();
            }
            KeyCode::Char('r' | 'R') if matches!(dialog.shows, PushShows::Failed { .. }) => {
                self.go_on_with_push();
            }
            KeyCode::Tab | KeyCode::BackTab | KeyCode::Left | KeyCode::Right if has_choice => {
                dialog.field = match dialog.field {
                    PushField::Close => PushField::Go,
                    PushField::Go => PushField::Close,
                };
            }
            KeyCode::Up => scroll_by(&dialog.scroll, -1),
            KeyCode::Down => scroll_by(&dialog.scroll, 1),
            KeyCode::PageUp => dialog.turn(-1),
            KeyCode::PageDown => dialog.turn(1),
            KeyCode::Home => dialog.go_to_start(),
            KeyCode::End => dialog.go_to_end(),
            _ => {}
        }
    }

    fn close_push(&mut self) {
        let Some(dialog) = self.view.push_dialog.take() else {
            return;
        };
        match dialog.shows {
            PushShows::Plan(_) if dialog.has_choice() => {
                self.view.info(status_text!("nothing was pushed"));
            }
            // The human knows now, so the board counts again what is left.
            PushShows::Failed {
                push: Some(push), ..
            } => {
                push_apart::forget(&self.store, &self.board, &push.id);
                self.follow_push();
            }
            PushShows::Asking
            | PushShows::Plan(_)
            | PushShows::UnderWay(_)
            | PushShows::Pushed(_)
            | PushShows::Failed { push: None, .. } => {}
        }
    }

    /// The human has confirmed what they see, or wants to try it again. That also begins with the
    /// question, because nothing is pushed that nobody has seen.
    fn go_on_with_push(&mut self) {
        let Some(dialog) = self.view.push_dialog.as_ref() else {
            return;
        };
        if !dialog.has_choice() {
            return;
        }
        let PushShows::Plan(plan) = &dialog.shows else {
            if let PushShows::Failed {
                push: Some(push), ..
            } = &dialog.shows
            {
                push_apart::forget(&self.store, &self.board, &push.id);
            }
            // If another window has pushed meanwhile, this shows what has become of that.
            self.open_push();
            return;
        };
        // Another window may have pushed exactly this while the question was open.
        let confirmed = Confirmed::of(plan);
        let already_pushed = push_apart::last(&self.store, &self.board).is_some_and(|last| {
            last.began_at >= dialog.opened_at
                && matches!(last.outcome, Some(Outcome::Pushed { .. }))
                && last.confirmed == confirmed
        });
        if already_pushed {
            let (commits, place) = (ui::commit_count(plan.unpushed.commits), plan.place());
            self.view.push_dialog = None;
            self.view.push = None;
            self.view.unpushed = Unpushed::default();
            self.look_for_unpushed();
            self.reload_requested = true;
            self.view
                .info(status_text!("pushed {} to {}", commits, place));
            return;
        }
        let begun = push_apart::begin(&self.store, &self.board, plan);
        let (commits, place) = (ui::commit_count(plan.unpushed.commits), plan.place());
        let has_begun = begun.is_ok();
        match begun {
            Ok(()) => {
                self.view.push_dialog = None;
                self.view.info(status_text!(
                    "pushing {} to {}; the board can be used meanwhile",
                    commits,
                    place
                ));
            }
            Err(error) => {
                let shows = self.not_possible(&error);
                self.view.push_dialog = Some(PushDialog::new(shows));
            }
        }
        self.view.push = push_apart::last(&self.store, &self.board);
        if has_begun && let Some(push) = &mut self.view.push {
            // If it has ended already, the next look at it says what has come of it.
            push.outcome = None;
        }
    }
}

fn is_under_way(push: &Option<BoardPush>) -> bool {
    push.as_ref().is_some_and(|push| push.outcome.is_none())
}

#[cfg(test)]
mod tests {
    use super::*;

    use std::time::{Duration, Instant};

    use crossterm::event::KeyModifiers;
    use ratatui::layout::Rect;

    use crate::config::Config;
    use crate::service::joined_boards::tests::Joining;
    use crate::service::push::tests::Desk;
    use crate::store::Store;
    use crate::test_fake::write_fake;
    use crate::tui::app::joined_tests::open_here;
    use crate::tui::app::test_support::*;
    use crate::tui::app::{FormField, Modal, Target};

    /// A window with the board of the `desk`.
    fn window(desk: &Desk) -> App {
        // No agent of the user is asked for.
        herdr_listing(desk.dir.path(), "w1:p1", "idle");
        let store = Store::open(desk.store.path().expect("a file")).expect("store");
        let mut app = App::for_board(store, desk.board.clone(), desk.config.clone());
        app.reload();
        settle(&mut app);
        app
    }

    /// Go on as the board does, until `is_there`.
    fn wait_until(app: &mut App, what: &str, is_there: impl Fn(&App) -> bool) {
        let began = Instant::now();
        while !is_there(app) {
            // Only something that never comes waits this long.
            assert!(began.elapsed() < Duration::from_secs(60), "no {what}");
            std::thread::sleep(Duration::from_millis(2));
            app.poll_push();
            app.reload_if_changed();
        }
    }

    /// Git has looked at the repository.
    fn settle(app: &mut App) {
        wait_until(app, "look", |app| app.pushing.looking.is_none());
    }

    fn press(app: &mut App, code: KeyCode) {
        app.handle_key(code, KeyModifiers::NONE);
    }

    /// Open the question, and wait for the answer of the remote.
    fn ask(app: &mut App) {
        press(app, KeyCode::Char('>'));
        wait_for_answer(app);
    }

    fn wait_for_answer(app: &mut App) {
        wait_until(app, "answer", |app| {
            let dialog = app.view.push_dialog.as_ref().expect("the question");
            !matches!(dialog.shows, PushShows::Asking)
        });
    }

    fn wait_for_end(app: &mut App) {
        wait_until(app, "end", |app| !is_under_way(&app.view.push));
        settle(app);
    }

    /// The items that the header counts.
    fn counted(app: &App) -> usize {
        app.view.unpushed.items.len()
    }

    #[test]
    fn only_a_yes_to_the_question_pushes() {
        let desk = Desk::new(&["one", "two"]);
        let mut app = window(&desk);
        assert_eq!(app.view.unpushed, Unpushed::default());
        let before = desk.at_origin();
        desk.merge("S-1", "--no-ff");
        let merged = desk.merge("S-2", "--no-ff");
        app.reload();
        settle(&mut app);
        assert_eq!(counted(&app), 2);

        // All but the yes, beginning with the key of a habit.
        for keys in [
            &[KeyCode::Enter][..],
            &[KeyCode::Esc],
            &[KeyCode::Char('q')],
            &[KeyCode::Char('n')],
            &[KeyCode::Tab, KeyCode::Left, KeyCode::Enter],
            &[KeyCode::Char(' '), KeyCode::Char('>'), KeyCode::Esc],
        ] {
            ask(&mut app);
            let shown = shown(&app);
            for text in ["Push 4 commits to origin/main?", "- S-1 one", "- S-2 two"] {
                assert!(shown.contains(text), "no {text}: {shown}");
            }
            keys.iter().for_each(|key| press(&mut app, *key));
            assert_eq!(app.view.active_modal(), None, "{keys:?}");
            assert_eq!(app.view.status, "nothing was pushed", "{keys:?}");
            assert_eq!(app.view.push, None, "{keys:?}");
            assert_eq!(push_apart::last(&app.store, &app.board), None);
        }
        // Before there is anything to say yes to.
        press(&mut app, KeyCode::Char('>'));
        press(&mut app, KeyCode::Char('y'));
        assert_eq!(app.view.active_modal(), Some(Modal::Push));
        wait_for_answer(&mut app);
        assert_eq!(app.view.push, None);
        assert_eq!(desk.at_origin(), before);

        press(&mut app, KeyCode::Char('y'));
        assert_eq!(app.view.active_modal(), None);
        assert!(
            app.view
                .status
                .starts_with("pushing 4 commits to origin/main")
        );
        wait_for_end(&mut app);
        assert_eq!(app.view.status, "pushed 4 commits to origin/main");
        assert!(!app.view.status_is_error);
        assert_eq!(desk.at_origin(), merged);
        assert_eq!(app.view.unpushed, Unpushed::default());
        assert!(!shown(&app).contains("not pushed"));

        ask(&mut app);
        let shown = shown(&app);
        assert!(
            shown.contains("origin/main has all that is merged"),
            "{shown}"
        );
        press(&mut app, KeyCode::Char('y'));
        assert_eq!(app.view.push, None);
        press(&mut app, KeyCode::Enter);
        assert_eq!(app.view.active_modal(), None);
    }

    /// Where a finger hits `target` in the middle.
    fn place_of(app: &App, screen: Rect, target: Target) -> (u16, u16) {
        let targets = app.view.targets.borrow();
        let all = screen.positions();
        let hits: Vec<_> = all
            .filter(|at| targets.at(at.x, at.y) == Some(target))
            .collect();
        let at = hits.get(hits.len() / 2).expect("it is on the screen");
        (at.x, at.y)
    }

    #[test]
    fn taps_are_enough() {
        let (close, go) = (PushField::Close, PushField::Go);
        // A tablet held upright, and a small pane. Between two taps there is any time.
        for (screen, pause) in [
            (Rect::new(0, 0, 60, 40), 150),
            (Rect::new(0, 0, 34, 12), 3000),
        ] {
            let desk = Desk::new(&["one"]);
            let merged = desk.merge("S-1", "--no-ff");
            let mut app = window(&desk);
            let mut now = Instant::now();
            let mut tap = |app: &mut App, target| {
                now += Duration::from_millis(pause);
                // It draws the board first.
                click_on(app, screen, (0, screen.height - 1), now);
                let at = place_of(app, screen, target);
                assert!(click_on(app, screen, at, now), "{target:?}");
            };
            let button = |field| Target::Field(FormField::Push(field));

            tap(&mut app, Target::Push);
            wait_for_answer(&mut app);
            tap(&mut app, button(close));
            assert_eq!(app.view.active_modal(), None);
            assert_eq!(app.view.push, None);

            tap(&mut app, Target::Push);
            wait_for_answer(&mut app);
            tap(&mut app, button(go));
            assert_eq!(app.view.active_modal(), Some(Modal::Push), "only chosen");
            assert_eq!(app.view.push, None);
            tap(&mut app, button(go));
            assert_eq!(app.view.active_modal(), None);
            wait_for_end(&mut app);
            assert_eq!(desk.at_origin(), merged);
        }
    }

    /// Otherwise each refresh would read all items once more to count what is not pushed.
    #[test]
    fn a_refresh_without_news_writes_nothing() {
        let desk = Desk::new(&["one"]);
        desk.merge("S-1", "--no-ff");
        let mut app = window(&desk);
        let before = app.store.written().expect("read");
        for _ in 0..3 {
            app.reload();
            settle(&mut app);
        }
        assert_eq!(app.store.written().expect("read"), before);
        assert_eq!(counted(&app), 1);
    }

    /// In a window of the size that a tablet has for a pane. The question and the reason are longer
    /// than that, and nobody has a wheel there.
    #[test]
    fn taps_turn_the_pages_of_the_question_and_of_the_reason() {
        let titles: Vec<String> = (1..=12).map(|item| format!("item {item}")).collect();
        let desk = Desk::new(&titles.iter().map(String::as_str).collect::<Vec<_>>());
        for item in 1..=12 {
            desk.merge(&format!("S-{item}"), "--no-ff");
        }
        let hook = desk.repo().join(".git/hooks/pre-push");
        let lines = "i=1; while [ $i -le 700 ]; do echo \"test $i passed\"; i=$((i+1)); done";
        let script = format!("#!/bin/sh\necho 'error: no licence'\n{lines}\nexit 1\n");
        write_fake(&hook, script);
        let mut app = window(&desk);

        let screen = Rect::new(0, 0, 34, 12);
        let now = Cell::new(Instant::now());
        // So fast that two of them are a double click.
        let tap = |app: &mut App, key: KeyCode| {
            now.set(now.get() + Duration::from_millis(150));
            let at = place_of(app, screen, Target::Key(key, KeyModifiers::NONE));
            click_on(app, screen, at, now.get());
            shown_on(app, screen)
        };
        // All pages from here on, in the direction of `key`.
        let turn = |app: &mut App, key: KeyCode| {
            let mut pages = vec![shown_on(app, screen)];
            loop {
                let next = tap(app, key);
                if pages.last() == Some(&next) {
                    return pages;
                }
                assert!(pages.len() < 500, "it does not end");
                pages.push(next);
            }
        };
        let (first, last) = (KeyCode::Home, KeyCode::End);
        let (back, on) = (KeyCode::PageUp, KeyCode::PageDown);

        ask(&mut app);
        let pages = turn(&mut app, on);
        for item in 1..=12 {
            let line = format!("- S-{item} item {item} ");
            assert!(pages.concat().contains(&line), "no {line}: {pages:?}");
        }
        assert_eq!(tap(&mut app, first), pages[0]);
        assert_eq!(Some(&tap(&mut app, last)), pages.last());
        assert_eq!(turn(&mut app, back).last(), Some(&pages[0]));
        assert_eq!(app.view.push, None, "nobody has confirmed it");

        press(&mut app, KeyCode::Char('y'));
        wait_for_end(&mut app);
        press(&mut app, KeyCode::Char('>'));
        let pages = turn(&mut app, on);
        let all = pages.concat();
        assert!(all.contains("error: no licence"), "{all}");
        for test in 1..=700 {
            let line = format!("test {test} passed");
            assert!(all.contains(&line), "no {line}");
        }
        assert!(pages.last().is_some_and(|page| page.contains("refs")));
        assert_eq!(tap(&mut app, first), pages[0]);
        assert_eq!(Some(&tap(&mut app, last)), pages.last());
        assert_eq!(app.view.active_modal(), Some(Modal::Push));
    }

    /// Half a megabyte, as a whole test suite writes it, with the only error in the middle.
    #[test]
    fn taps_find_what_is_in_the_middle_of_a_long_log() {
        let desk = Desk::new(&["one"]);
        desk.merge("S-1", "--no-ff");
        let log = desk.dir.path().join("log");
        let line = |line: usize| match line {
            3001 => "CAUSE: no permission\n".to_string(),
            6000 => "LAST\n".to_string(),
            _ => format!("test {line} {}\n", "passed ".repeat(12)),
        };
        let text: String = (1..=6000).map(line).collect();
        assert!(text.len() > 540_000);
        std::fs::write(&log, text).expect("write");
        let hook = desk.repo().join(".git/hooks/pre-push");
        write_fake(
            &hook,
            format!("#!/bin/sh\ncat '{}'\nexit 1\n", log.display()),
        );
        let mut app = window(&desk);
        ask(&mut app);
        press(&mut app, KeyCode::Char('y'));
        wait_for_end(&mut app);

        // A tablet held upright, and a small pane.
        for (screen, pages) in [(Rect::new(0, 0, 60, 40), 6), (Rect::new(0, 0, 34, 12), 50)] {
            let mut now = Instant::now();
            let mut tap = |app: &mut App, target| {
                now += Duration::from_millis(150);
                // It draws the board first.
                click_on(app, screen, (0, screen.height - 1), now);
                let at = place_of(app, screen, target);
                assert!(click_on(app, screen, at, now), "{target:?}");
                shown_on(app, screen)
            };
            let key = |key| Target::Key(key, KeyModifiers::NONE);
            tap(&mut app, Target::Push);
            let top = tap(&mut app, key(KeyCode::Home));
            assert!(top.contains("The push to"), "{top}");
            let last = {
                let targets = app.view.targets.borrow();
                let mut all = screen.positions();
                let bar = all.find_map(|at| match targets.at(at.x, at.y) {
                    Some(Target::Scroll(_, last)) => Some(last),
                    _ => None,
                });
                bar.expect("the scroll bar")
            };
            // To the middle, and from a little above it on page by page.
            (0..6).for_each(|_| drop(tap(&mut app, Target::Scroll(last / 2, last))));
            (0..pages / 2).for_each(|_| drop(tap(&mut app, key(KeyCode::PageUp))));
            let mut shown = shown_on(&app, screen);
            let mut turned = 0;
            while !shown.contains("CAUSE: no permission") {
                turned += 1;
                assert!(turned <= pages, "not found: {shown}");
                shown = tap(&mut app, key(KeyCode::PageDown));
            }
            // The same page again, from below.
            tap(&mut app, key(KeyCode::PageDown));
            let back = tap(&mut app, key(KeyCode::PageUp));
            assert_eq!(back, shown);
            let end = tap(&mut app, Target::Scroll(last, last));
            assert!(end.contains("LAST") && end.contains("refs"), "{end}");
            assert_eq!(tap(&mut app, Target::Scroll(0, last)), top);
            // Nothing was pushed or forgotten by all that.
            assert!(is_failed(&app));
            app.view.push_dialog = None;
        }
    }

    fn is_failed(app: &App) -> bool {
        let last = push_apart::last(&app.store, &app.board).expect("the push");
        matches!(last.outcome, Some(Outcome::Failed(_)))
    }

    #[test]
    fn a_failure_shows_all_of_its_reason_until_the_human_has_seen_it() {
        let desk = Desk::new(&["one"]);
        let before = desk.at_origin();
        let merged = desk.merge("S-1", "--no-ff");
        let hook = desk.repo().join(".git/hooks/pre-push");
        let lines = "i=1; while [ $i -le 60 ]; do echo \"test $i\"; i=$((i+1)); done";
        write_fake(&hook, format!("#!/bin/sh\n{lines}\nexit 1\n"));
        let mut app = window(&desk);
        ask(&mut app);
        press(&mut app, KeyCode::Char('y'));
        wait_for_end(&mut app);
        assert_eq!(
            app.view.status,
            "the push to origin/main failed; press > to see why"
        );
        assert!(app.view.status_is_error);
        assert!(shown(&app).contains("push failed (>)"));
        assert_eq!(desk.at_origin(), before);

        // A window that opens later knows of it as well, but that is no news.
        let mut later = window(&desk);
        assert_eq!(later.view.status, "");
        for app in [&mut later, &mut app] {
            press(app, KeyCode::Char('>'));
            let top = shown(app);
            assert!(top.contains("The push to origin/main has failed"), "{top}");
            assert!(top.contains("test 1 "), "{top}");
            press(app, KeyCode::PageDown);
            (0..10).for_each(|_| press(app, KeyCode::PageDown));
            let end = shown(app);
            assert!(end.contains("test 60 "), "{end}");
            assert!(end.contains("error: failed to push some refs"), "{end}");
        }

        // To try it again begins with the question.
        std::fs::remove_file(&hook).expect("remove the hook");
        press(&mut app, KeyCode::Tab);
        press(&mut app, KeyCode::Enter);
        wait_for_answer(&mut app);
        assert_eq!(desk.at_origin(), before);
        press(&mut app, KeyCode::Char('y'));
        wait_for_end(&mut app);
        assert_eq!(desk.at_origin(), merged);

        press(&mut later, KeyCode::Esc);
        assert_eq!(later.view.push, None);
    }

    /// Two windows show the same failure. One of them tries it again, and that fails as well, before
    /// the other one is done with the first. Nobody has seen the second failure yet.
    #[test]
    fn who_is_done_with_an_old_failure_does_not_lose_the_next_one() {
        let desk = Desk::new(&["one"]);
        desk.merge("S-1", "--no-ff");
        let hook = desk.repo().join(".git/hooks/pre-push");
        let refuse = |text: &str| write_fake(&hook, format!("#!/bin/sh\necho {text}\nexit 1\n"));
        let fail = |app: &mut App, text| {
            refuse(text);
            press(app, KeyCode::Char('y'));
            wait_for_end(app);
        };
        let (close, again) = (KeyCode::Esc, KeyCode::Char('r'));
        let mut app = window(&desk);
        ask(&mut app);
        for (old, new, key) in [
            ("FIRST_FAILURE", "SECOND_FAILURE", close),
            ("THIRD_FAILURE", "FOURTH_FAILURE", again),
        ] {
            fail(&mut app, old);
            let mut other = window(&desk);
            press(&mut other, KeyCode::Char('>'));
            assert!(shown(&other).contains(old), "{old}");
            press(&mut app, KeyCode::Char('>'));
            press(&mut app, again);
            wait_for_answer(&mut app);
            fail(&mut app, new);

            press(&mut other, key);
            if key == close {
                assert_eq!(other.view.active_modal(), None);
                assert!(shown(&other).contains("push failed (>)"));
                press(&mut other, KeyCode::Char('>'));
            }
            for app in [&mut other, &mut app] {
                if app.view.active_modal().is_none() {
                    press(app, KeyCode::Char('>'));
                }
                let shown = shown(app);
                assert!(shown.contains(new) && !shown.contains(old), "{shown}");
            }

            // Now somebody has seen it.
            press(&mut other, again);
            wait_for_answer(&mut other);
            assert_eq!(push_apart::last(&app.store, &app.board), None);
            press(&mut app, again);
            wait_for_answer(&mut app);
        }
    }

    /// The question of this window got no answer, and another window has pushed since.
    #[test]
    fn who_asks_again_without_an_answer_does_not_lose_a_failure() {
        let desk = Desk::new(&["one"]);
        desk.merge("S-1", "--no-ff");
        let mut app = window(&desk);
        ask(&mut app);
        let mut other = window(&desk);
        let away = desk.dir.path().join("away");
        std::fs::rename(desk.origin(), &away).expect("take the remote away");
        ask(&mut other);
        assert!(shown(&other).contains("This cannot be pushed"));
        std::fs::rename(&away, desk.origin()).expect("bring it back");

        let hook = desk.repo().join(".git/hooks/pre-push");
        write_fake(&hook, "#!/bin/sh\necho FIRST_FAILURE\nexit 1\n");
        press(&mut app, KeyCode::Char('y'));
        wait_for_end(&mut app);
        press(&mut other, KeyCode::Char('r'));
        let shown = shown(&other);
        assert!(shown.contains("FIRST_FAILURE"), "{shown}");
    }

    #[test]
    fn whoever_closes_a_failed_push_gets_the_number_back() {
        let desk = Desk::new(&["one"]);
        desk.merge("S-1", "--no-ff");
        let hook = desk.repo().join(".git/hooks/pre-push");
        write_fake(&hook, "#!/bin/sh\nexit 1\n");
        let mut app = window(&desk);
        ask(&mut app);
        press(&mut app, KeyCode::Char('y'));
        press(&mut app, KeyCode::Char('>'));
        wait_for_end(&mut app);
        // It was open and has turned into the reason.
        let dialog = app.view.push_dialog.as_ref().expect("the question");
        assert!(matches!(dialog.shows, PushShows::Failed { .. }));
        press(&mut app, KeyCode::Enter);
        app.reload_if_changed();
        assert_eq!(app.view.status, "the push to origin/main failed");
        let shown = shown(&app);
        assert!(shown.contains("1 item not pushed (>)"), "{shown}");
    }

    #[test]
    fn a_remote_that_does_not_answer_is_explained_in_the_question() {
        let desk = Desk::new(&["one"]);
        desk.merge("S-1", "--no-ff");
        let mut app = window(&desk);
        std::fs::remove_dir_all(desk.origin()).expect("remove the remote");
        ask(&mut app);
        let shown = shown(&app);
        for text in ["This cannot be pushed", "does not appear to be a git"] {
            assert!(shown.contains(text), "no {text}: {shown}");
        }
        press(&mut app, KeyCode::Enter);
        assert_eq!(app.view.active_modal(), None);
        assert_eq!(counted(&app), 1);
    }

    /// The human does not wait for the remote.
    #[test]
    fn a_question_that_was_closed_does_not_come_back() {
        let desk = Desk::new(&["one"]);
        desk.merge("S-1", "--no-ff");
        let mut app = window(&desk);
        press(&mut app, KeyCode::Char('>'));
        press(&mut app, KeyCode::Esc);
        wait_until(&mut app, "answer", |app| app.pushing.asking.is_none());
        assert_eq!(app.view.active_modal(), None);
        assert_eq!(app.view.status, "");
    }

    #[test]
    fn another_window_sees_the_push_and_what_comes_of_it() {
        let desk = Desk::new(&["one"]);
        desk.merge("S-1", "--no-ff");
        let hook = desk.repo().join(".git/hooks/pre-push");
        let go = desk.dir.path().join("go");
        let test_runs = crate::test_script::while_test_runs(desk.dir.path());
        let waits = format!(
            "until [ -e '{}' ]; do {test_runs} || break; sleep 0.01; done",
            go.display()
        );
        write_fake(&hook, format!("#!/bin/sh\n{waits}\n"));
        let (mut app, mut other) = (window(&desk), window(&desk));
        ask(&mut app);
        ask(&mut other);
        press(&mut app, KeyCode::Char('y'));
        // It has the question open, and is too late.
        press(&mut other, KeyCode::Char('y'));
        let shown_there = shown(&other);
        assert!(shown_there.contains("is under way"), "{shown_there}");
        press(&mut other, KeyCode::Esc);

        for app in [&mut app, &mut other] {
            app.reload();
            settle(app);
            assert!(shown(app).contains("pushing… (>)"));
            // The board goes on meanwhile.
            press(app, KeyCode::Char('?'));
            assert_eq!(app.view.active_modal(), Some(Modal::Help));
            press(app, KeyCode::Esc);
            press(app, KeyCode::Char('>'));
            let shown = shown(app);
            assert!(
                shown.contains("Pushing 2 commits to origin/main"),
                "{shown}"
            );
        }
        press(&mut other, KeyCode::Esc);

        std::fs::write(&go, "").expect("let it go on");
        for app in [&mut app, &mut other] {
            wait_for_end(app);
            assert_eq!(app.view.unpushed, Unpushed::default());
        }
        // The window that still had it open shows the result; the other one had none.
        assert_eq!(app.view.active_modal(), Some(Modal::Push));
        let result = shown(&app);
        assert!(
            result.contains("Pushed 2 commits to origin/main"),
            "{result}"
        );
        assert_eq!(other.view.active_modal(), None);
        assert_eq!(other.view.status, "pushed 2 commits to origin/main");
        press(&mut app, KeyCode::Esc);
        assert_eq!(app.view.active_modal(), None);
        app.reload_if_changed();
        assert_eq!(app.view.status, "pushed 2 commits to origin/main");
    }

    #[test]
    fn what_was_merged_during_the_push_is_counted_again() {
        let desk = Desk::new(&["one", "two"]);
        let shown = desk.merge("S-1", "--no-ff");
        let mut app = window(&desk);
        ask(&mut app);
        desk.merge("S-2", "--no-ff");
        press(&mut app, KeyCode::Char('y'));
        wait_for_end(&mut app);
        assert_eq!(desk.at_origin(), shown);
        assert_eq!(
            app.view.status,
            "pushed 2 commits to origin/main · merged meanwhile and not pushed yet: 2 commits"
        );
        assert_eq!(app.view.unpushed.items[0].key, "S-2");
    }

    #[test]
    fn the_header_waits_for_the_push_address_and_then_counts_what_push_lists() {
        let desk = Desk::new(&["one"]);
        let base = desk.at_origin();
        let pushed = desk.pushed("push.git", &base);
        desk.merge("S-1", "--no-ff");
        // The fetch address gets everything; the push address lacks it.
        desk.git_in(&desk.repo(), &["push", "-q", "origin", "main"]);
        let pushurl = pushed.to_str().expect("utf8").to_string();
        desk.set("remote.origin.pushurl", &pushurl);
        let mut app = window(&desk);
        assert_eq!(app.view.unpushed, Unpushed::default());
        assert!(!shown(&app).contains("not pushed"), "{}", shown(&app));

        ask(&mut app);
        press(&mut app, KeyCode::Esc);
        settle(&mut app);
        let shown = shown(&app);
        assert!(shown.contains("1 item not pushed (>)"), "{shown}");
        assert_eq!(counted(&app), 1);
    }

    #[test]
    fn the_header_counts_everything_when_the_push_address_has_no_branch_yet() {
        let desk = Desk::new(&["one"]);
        let pushed = desk.dir.path().join("push.git");
        let pushurl = pushed.to_str().expect("utf8").to_string();
        desk.git_in(
            desk.dir.path(),
            &["init", "-q", "--bare", "-b", "main", &pushurl],
        );
        desk.merge("S-1", "--no-ff");
        desk.set("remote.origin.pushurl", &pushurl);
        let mut app = window(&desk);
        assert_eq!(app.view.unpushed, Unpushed::default());
        assert!(!shown(&app).contains("not pushed"), "{}", shown(&app));

        ask(&mut app);
        press(&mut app, KeyCode::Esc);
        settle(&mut app);
        let shown = shown(&app);
        assert!(shown.contains("1 item not pushed (>)"), "{shown}");
        assert_eq!(counted(&app), 1);
    }

    #[test]
    fn without_a_remote_there_is_nothing_to_see_but_a_reason() {
        let desk = Desk::without_remote(&[]);
        let mut app = window(&desk);
        assert_eq!(app.view.unpushed, Unpushed::default());
        ask(&mut app);
        let shown = shown(&app);
        assert!(
            shown.contains("do not say where main is pushed to"),
            "{shown}"
        );
        assert!(shown.contains("remote add origin ADDRESS"), "{shown}");
    }

    /// Two windows ask; the first pushes to the end while the second still has its question
    /// open. Confirming it does not push the same commit once more.
    #[test]
    fn a_question_that_another_window_has_answered_is_not_pushed_again() {
        let desk = Desk::new(&["one"]);
        let merged = desk.merge("S-1", "--no-ff");
        let (mut a, mut b) = (window(&desk), window(&desk));
        ask(&mut a);
        ask(&mut b);
        press(&mut a, KeyCode::Char('y'));
        wait_for_end(&mut a);
        assert_eq!(desk.at_origin(), merged);
        assert_eq!(b.view.active_modal(), Some(Modal::Push));

        press(&mut b, KeyCode::Char('y'));
        assert_eq!(b.view.active_modal(), None);
        assert_eq!(b.view.status, "pushed 2 commits to origin/main");
        let item = desk.store.get_item(desk.board.id, "S-1").unwrap().unwrap();
        let pushes = desk
            .store
            .events_for_item(item.id)
            .unwrap()
            .into_iter()
            .filter(|event| event.is(crate::domain::EventKind::Pushed))
            .count();
        assert_eq!(pushes, 1, "the same push was recorded twice");
        assert_eq!(desk.at_origin(), merged);
    }

    #[test]
    fn a_joined_board_shows_nothing_and_pushes_nothing() {
        let joining = Joining::new();
        let mut app = open_here(&joining, Config::default());
        app.view.unpushed.commits = 3;
        app.reload();
        assert_eq!(app.view.unpushed, Unpushed::default());
        assert!(app.pushing.looking.is_none());
        press(&mut app, KeyCode::Char('>'));
        assert_eq!(app.view.active_modal(), None);
        assert!(
            app.view.status.contains("read-only here"),
            "{}",
            app.view.status
        );
    }

    #[test]
    fn a_second_tap_does_not_hit_what_the_first_has_opened_or_closed() {
        let desk = Desk::new(&["one"]);
        desk.merge("S-1", "--no-ff");
        let hook = desk.repo().join(".git/hooks/pre-push");
        let lines = "i=1; while [ $i -le 40 ]; do echo \"test $i has passed on this computer\"; i=$((i+1)); done";
        write_fake(&hook, format!("#!/bin/sh\n{lines}\nexit 1\n"));
        let mut app = window(&desk);
        ask(&mut app);
        press(&mut app, KeyCode::Char('y'));
        wait_for_end(&mut app);
        assert!(shown(&app).contains("push failed (>)"));
        let screen = Rect::new(0, 0, 60, 12);
        let now = Instant::now();
        // The board is drawn before the tap.
        click_on(&mut app, screen, (0, screen.height - 1), now);
        let at = place_of(&app, screen, Target::Push);
        assert!(click_on(&mut app, screen, at, now));
        let dialog = app.view.push_dialog.as_ref().expect("the reason");
        let before = (dialog.first.get(), dialog.scroll.get());
        assert!(
            !click_on(&mut app, screen, at, now + Duration::from_millis(100)),
            "a double click on the header does nothing more"
        );
        let dialog = app.view.push_dialog.as_ref().expect("still open");
        assert_eq!((dialog.first.get(), dialog.scroll.get()), before);

        // The chosen Close button acts on the first tap; a second one does not select the
        // board behind it.
        app.view.select_column(0);
        let close = Target::Field(FormField::Push(PushField::Close));
        let at = place_of(&app, screen, close);
        let now = now + Duration::from_secs(1);
        assert!(click_on(&mut app, screen, at, now));
        assert_eq!(app.view.active_modal(), None, "closed with one tap");
        assert!(
            !click_on(&mut app, screen, at, now + Duration::from_millis(100)),
            "the second tap does nothing"
        );
        assert_eq!(app.view.selected_col, 0, "the board behind was not clicked");
    }

    /// A `pre-push` hook that does nothing until the `go` file exists.
    fn held_hook(desk: &Desk) -> std::path::PathBuf {
        let hook = desk.repo().join(".git/hooks/pre-push");
        let go = desk.dir.path().join("go");
        let test_runs = crate::test_script::while_test_runs(desk.dir.path());
        let waits = format!(
            "until [ -e '{}' ]; do {test_runs} || break; sleep 0.01; done",
            go.display()
        );
        write_fake(&hook, format!("#!/bin/sh\n{waits}\n"));
        go
    }

    /// Tap the Close button of the push window on a screen of this size.
    fn tap_close(app: &mut App, screen: Rect) {
        let now = Instant::now();
        // It draws the board first.
        click_on(app, screen, (0, screen.height - 1), now);
        let close = Target::Field(FormField::Push(PushField::Close));
        let at = place_of(app, screen, close);
        assert!(click_on(app, screen, at, now + Duration::from_millis(150)));
    }

    /// The push ends while its window is open: the window stays and says what has come of it.
    #[test]
    fn a_push_that_ends_while_its_window_is_open_shows_the_result() {
        let desk = Desk::new(&["one", "two"]);
        desk.merge("S-1", "--no-ff");
        desk.merge("S-2", "--no-ff");
        let go = held_hook(&desk);
        let mut app = window(&desk);
        ask(&mut app);
        press(&mut app, KeyCode::Char('y'));
        press(&mut app, KeyCode::Char('>'));
        let waiting = shown(&app);
        assert!(
            waiting.contains("Pushing 4 commits to origin/main"),
            "{waiting}"
        );

        std::fs::write(&go, "").expect("let it go on");
        wait_for_end(&mut app);
        assert_eq!(app.view.active_modal(), Some(Modal::Push));
        let shown = shown(&app);
        for text in [
            "Pushed 4 commits to origin/main",
            "origin/main has all that is merged",
        ] {
            assert!(shown.contains(text), "no {text}: {shown}");
        }

        press(&mut app, KeyCode::Esc);
        assert_eq!(app.view.active_modal(), None);
        app.reload_if_changed();
        assert_eq!(app.view.status, "pushed 4 commits to origin/main");
        assert_eq!(app.view.unpushed, Unpushed::default());
    }

    /// What was merged during the push is still there to push, and a tap closes the result.
    #[test]
    fn a_push_that_ends_with_more_merged_says_what_is_left_and_closes_by_a_tap() {
        let desk = Desk::new(&["one", "two"]);
        desk.merge("S-1", "--no-ff");
        let go = held_hook(&desk);
        let mut app = window(&desk);
        ask(&mut app);
        desk.merge("S-2", "--no-ff");
        press(&mut app, KeyCode::Char('y'));
        press(&mut app, KeyCode::Char('>'));

        std::fs::write(&go, "").expect("let it go on");
        wait_for_end(&mut app);
        assert_eq!(app.view.active_modal(), Some(Modal::Push));
        let result = shown(&app);
        for text in [
            "Pushed 2 commits to origin/main",
            "Merged meanwhile and not pushed yet: 2 commits",
        ] {
            assert!(result.contains(text), "no {text}: {result}");
        }

        tap_close(&mut app, Rect::new(0, 0, 60, 24));
        assert_eq!(app.view.active_modal(), None);
        assert_eq!(app.view.unpushed.items[0].key, "S-2");
        let after = shown(&app);
        assert!(after.contains("1 item not pushed (>)"), "{after}");
    }

    /// A failure that ends while its window is open shows the same reason as the header opens,
    /// and a tap closes it.
    #[test]
    fn a_failure_that_ends_while_its_window_is_open_shows_the_reason_and_closes_by_a_tap() {
        let desk = Desk::new(&["one"]);
        let before = desk.at_origin();
        desk.merge("S-1", "--no-ff");
        let hook = desk.repo().join(".git/hooks/pre-push");
        let go = desk.dir.path().join("go");
        let test_runs = crate::test_script::while_test_runs(desk.dir.path());
        let waits = format!(
            "until [ -e '{}' ]; do {test_runs} || break; sleep 0.01; done",
            go.display()
        );
        write_fake(
            &hook,
            format!("#!/bin/sh\n{waits}\necho 'error: no licence'\nexit 1\n"),
        );

        let mut app = window(&desk);
        ask(&mut app);
        press(&mut app, KeyCode::Char('y'));
        press(&mut app, KeyCode::Char('>'));
        std::fs::write(&go, "").expect("let it go on");
        wait_for_end(&mut app);
        assert_eq!(app.view.active_modal(), Some(Modal::Push));
        assert_eq!(desk.at_origin(), before);

        // A window that opens later shows the same when the header opens it.
        let mut other = window(&desk);
        press(&mut other, KeyCode::Char('>'));
        for app in [&mut app, &mut other] {
            let shown = shown(app);
            for text in [
                "The push to origin/main has failed",
                "error: no licence",
                "What Git and the `pre-push` hook wrote:",
            ] {
                assert!(shown.contains(text), "no {text}: {shown}");
            }
        }

        tap_close(&mut app, Rect::new(0, 0, 60, 24));
        assert_eq!(app.view.active_modal(), None);
        let shown = shown(&app);
        assert!(!shown.contains("push failed"), "{shown}");
        assert!(shown.contains("1 item not pushed (>)"), "{shown}");
        press(&mut other, KeyCode::Esc);
        assert_eq!(other.view.active_modal(), None);
    }

    /// Both windows have the push window open while the push goes on. One of them closes the
    /// failure before the other has looked again: the other one shows the same failure instead
    /// of going on saying that the push is under way.
    #[test]
    fn a_failure_that_one_window_closes_shows_in_the_other_window_that_is_open() {
        let desk = Desk::new(&["one"]);
        desk.merge("S-1", "--no-ff");
        let hook = desk.repo().join(".git/hooks/pre-push");
        let go = desk.dir.path().join("go");
        let test_runs = crate::test_script::while_test_runs(desk.dir.path());
        let waits = format!(
            "until [ -e '{}' ]; do {test_runs} || break; sleep 0.01; done",
            go.display()
        );
        write_fake(
            &hook,
            format!("#!/bin/sh\n{waits}\necho 'error: no licence'\nexit 1\n"),
        );

        let (mut app, mut other) = (window(&desk), window(&desk));
        ask(&mut app);
        press(&mut app, KeyCode::Char('y'));
        for app in [&mut app, &mut other] {
            press(app, KeyCode::Char('>'));
            let shown = shown(app);
            assert!(
                shown.contains("Pushing 2 commits to origin/main"),
                "{shown}"
            );
        }

        std::fs::write(&go, "").expect("let it go on");
        wait_for_end(&mut app);
        assert_eq!(app.view.active_modal(), Some(Modal::Push));
        assert!(shown(&app).contains("error: no licence"), "{}", shown(&app));

        // This window is done with the failure before the other one has looked again.
        press(&mut app, KeyCode::Esc);
        assert_eq!(app.view.active_modal(), None);
        assert!(!shown(&app).contains("push failed"), "{}", shown(&app));
        assert_eq!(other.view.active_modal(), Some(Modal::Push));

        wait_for_end(&mut other);
        assert_eq!(other.view.active_modal(), Some(Modal::Push));
        let result = shown(&other);
        for text in [
            "The push to origin/main has failed",
            "error: no licence",
            "What Git and the `pre-push` hook wrote:",
        ] {
            assert!(result.contains(text), "no {text}: {result}");
        }
        assert!(!result.contains("Pushing"), "{result}");

        press(&mut other, KeyCode::Esc);
        assert_eq!(other.view.active_modal(), None);
        let after = shown(&other);
        assert!(!after.contains("push failed"), "{after}");
        assert!(after.contains("1 item not pushed (>)"), "{after}");
    }
}
