//! The Retrospective overlay, and going on to it and the Sprint Review once a
//! sprint has closed.

use std::path::Path;

use crossterm::event::KeyCode;

use super::agents::shortened;
use super::drafts::{self, FormDraft};
use super::forms::{TextEditRequest, TextTarget};
use super::view::{RetroView, RetroWork, SprintEventPrompt, SprintView};
use super::{App, RetroDrafted};
use crate::domain::{ScrumEvent, Sprint, SprintState};
use crate::service::planner_cwd;
use crate::service::retro::{
    RetroDraft, RetroNotes, build_retro, draft_system_prompt, notes_in_document, request_draft,
    retro_doc_path, write_retro,
};
use crate::service::sprint_events::{DocumentOutcome, event_sprint};
use crate::tui::ui::{self, StatusText, status_text};

/// What to do about a document that exists already.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum ExistingDocument {
    Overwrite,
    /// It is what the human wants, so the event counts as held.
    Keep,
    Undecided,
}

impl ExistingDocument {
    pub(super) fn from_key(code: KeyCode) -> Option<Self> {
        match code {
            KeyCode::Char('y') | KeyCode::Char('Y') => Some(Self::Overwrite),
            KeyCode::Char('k') | KeyCode::Char('K') => Some(Self::Keep),
            KeyCode::Char('n') | KeyCode::Char('N') | KeyCode::Esc => Some(Self::Undecided),
            _ => None,
        }
    }
}

impl App {
    /// The sprint a Review or Retrospective opens for: the one on screen if it
    /// has started, so that earlier ones stay within reach, else the active or
    /// the last closed one.
    pub(super) fn sprint_for_event(&self) -> anyhow::Result<Sprint> {
        if let SprintView::Sprint(id) = self.view.sprint_view
            && let Some(sprint) = self.store.sprint_by_id(id)?
            && sprint.state != SprintState::Planned
        {
            return Ok(sprint);
        }
        event_sprint(&self.store, self.board.id, None)
    }

    /// `path` as seen from the repository.
    pub(super) fn shown_path(&self, path: &Path) -> String {
        let root = self.board.repo_root.as_deref().unwrap_or_default();
        path.strip_prefix(root)
            .unwrap_or(path)
            .display()
            .to_string()
    }

    // -- After a sprint closed ----------------------------------------------

    /// Ask about the Sprint Review and the Retrospective, unless they were held
    /// while the sprint was still active.
    pub(super) fn ask_about_events(&mut self, sprint: &Sprint) {
        let event = if sprint.review_held_at.is_none() {
            ScrumEvent::SprintReview
        } else {
            ScrumEvent::Retrospective
        };
        self.ask_about(sprint, event, None);
    }

    /// The sprint is no longer active. The CLI or `sync --watch` may have closed
    /// it, not only this board.
    pub(super) fn ask_if_closed(&mut self, sprint_id: i64) {
        if self.view.event_prompt.is_none()
            && let Ok(Some(sprint)) = self.store.sprint_by_id(sprint_id)
            && sprint.state == SprintState::Closed
        {
            self.ask_about_events(&sprint);
        }
    }

    /// `wrote` is the document of the event before this one.
    pub(super) fn ask_about(&mut self, sprint: &Sprint, event: ScrumEvent, wrote: Option<String>) {
        if event == ScrumEvent::Retrospective && sprint.retro_held_at.is_some() {
            return;
        }
        self.view.event_prompt = Some(SprintEventPrompt {
            sprint: sprint.clone(),
            event,
            wrote,
        });
    }

    pub(super) fn key_event_prompt(&mut self, code: KeyCode) {
        let quit = self.view.keymap.is_quit(code);
        let Some(prompt) = &self.view.event_prompt else {
            return;
        };
        let review = prompt.event == ScrumEvent::SprintReview;
        if quit || matches!(code, KeyCode::Char('n' | 'N') | KeyCode::Esc) {
            self.view.event_prompt = None;
            self.view.info(status_text!(
                "later: I opens the Sprint Review, T the Retrospective"
            ));
            return;
        }
        match code {
            KeyCode::Char('y') | KeyCode::Char('Y') | KeyCode::Enter => {
                let sprint = prompt.sprint.clone();
                self.view.event_prompt = None;
                if review {
                    self.open_sprint_review(&sprint, true);
                } else {
                    self.open_retro(&sprint);
                }
            }
            KeyCode::Char('s') | KeyCode::Char('S') if review => {
                let sprint = prompt.sprint.clone();
                self.view.event_prompt = None;
                self.open_retro(&sprint);
            }
            _ => {}
        }
    }

    // -- The Retrospective ---------------------------------------------------

    pub(super) fn open_retro(&mut self, sprint: &Sprint) {
        let retro = match build_retro(&self.store, &self.board, sprint) {
            Ok(retro) => retro,
            Err(error) => {
                self.view
                    .error(status_text!("retro: {}", format_args!("{error:#}")));
                return;
            }
        };
        let sprint_id = retro.sprint.id;
        let work = self.retro_work.remove(&sprint_id).or_else(|| {
            let draft = self.saved_draft(&drafts::retro_key(sprint_id));
            draft.and_then(FormDraft::into_retro_work)
        });
        let work = work.unwrap_or_else(|| RetroWork {
            notes: notes_in_document(&self.board, &retro).unwrap_or_default(),
            ..RetroWork::default()
        });
        self.view.retro = Some(RetroView {
            retro,
            work,
            selected_action: 0,
            scroll: Default::default(),
            show_action: Default::default(),
            existing: None,
            asks_to_discard_notes: false,
            message: None,
        });
    }

    /// Notes that are not in a document yet wait for the next time.
    fn close_retro(&mut self) {
        let Some(view) = self.view.retro.take() else {
            return;
        };
        let unfinished = view.work.is_unwritten() || view.work.drafting;
        if unfinished {
            self.retro_work.insert(view.retro.sprint.id, view.work);
        }
        self.view.info(if unfinished {
            status_text!("retrospective closed · T brings the notes back")
        } else {
            status_text!("retrospective closed")
        });
    }

    pub(super) fn key_retro(&mut self, code: KeyCode) {
        let quit = self.view.keymap.is_quit(code);
        if matches!(code, KeyCode::Char(' ' | 'd' | 'e' | 'w'))
            && !quit
            && self.guard_on_main_machine()
        {
            return;
        }
        let Some(view) = &mut self.view.retro else {
            return;
        };
        if view.existing.is_some() {
            let answer = if quit {
                Some(ExistingDocument::Undecided)
            } else {
                ExistingDocument::from_key(code)
            };
            if let Some(answer) = answer {
                view.existing = None;
                match answer {
                    ExistingDocument::Overwrite => self.write_retro(true),
                    ExistingDocument::Keep => self.keep_retro(),
                    ExistingDocument::Undecided => {}
                }
            }
            return;
        }
        if view.asks_to_discard_notes {
            let no = quit || matches!(code, KeyCode::Char('n' | 'N') | KeyCode::Esc);
            if no || matches!(code, KeyCode::Char('y' | 'Y')) {
                view.asks_to_discard_notes = false;
                if !no {
                    self.discard_retro_notes();
                }
            }
            return;
        }
        let close = quit || code == KeyCode::Esc || code == KeyCode::Char('T');
        match code {
            _ if close => self.close_retro(),
            KeyCode::Up | KeyCode::Char('k') => view.scroll_by(-3),
            KeyCode::Down | KeyCode::Char('j') => view.scroll_by(3),
            KeyCode::PageUp => view.scroll_by(-10),
            KeyCode::PageDown => view.scroll_by(10),
            KeyCode::Home => view.scroll.set(0),
            KeyCode::End => view.scroll.set(u16::MAX),
            KeyCode::Tab => view.next_action(1),
            KeyCode::BackTab => view.next_action(-1),
            KeyCode::Char(' ') => {
                view.toggle_action();
                self.has_texts_to_keep = true;
            }
            KeyCode::Char('d') => self.draft_retro(),
            KeyCode::Char('e') => self.edit_retro(),
            KeyCode::Char('w') => self.write_retro(false),
            // The notes are nowhere else, so the key asks as well, and not only a click.
            KeyCode::Char('x') => view.asks_to_discard_notes = view.can_discard_notes(),
            KeyCode::Char('r') => self.refresh_retro(status_text!("retrospective refreshed")),
            _ => {}
        }
    }

    fn refresh_retro(&mut self, mut message: StatusText) {
        let Some(view) = &mut self.view.retro else {
            return;
        };
        match build_retro(&self.store, &self.board, &view.retro.sprint) {
            Ok(retro) => {
                view.retro = retro;
                view.show_message(message);
            }
            Err(error) => {
                message.push(status_text!("refresh: {}", format_args!("{error:#}")));
                view.show_message(message);
            }
        }
    }

    /// Go back to the notes that the document has. Without one there are none. What the planner is
    /// still drafting comes all the same.
    fn discard_retro_notes(&mut self) {
        // First, because an action in the document may have become an item meanwhile.
        self.refresh_retro(status_text!("your notes are discarded"));
        let Some(view) = &mut self.view.retro else {
            return;
        };
        let in_document = notes_in_document(&self.board, &view.retro);
        if in_document.is_some()
            && let Some(message) = &mut view.message
        {
            message.push(status_text!("these are the notes in the document"));
        }
        view.work = RetroWork {
            notes: in_document.unwrap_or_default(),
            drafting: view.work.drafting,
            ..RetroWork::default()
        };
        view.selected_action = 0;
        self.has_texts_to_keep = true;
    }

    pub(super) fn edit_retro(&mut self) {
        if let Some(view) = &self.view.retro {
            let hint = ui::tr(
                "Edit the notes. Mark an action with [x] to put it into the Product Backlog.",
            );
            self.long_text_request = Some(TextEditRequest {
                target: TextTarget::Retro,
                initial: view.work.notes.to_markdown(hint),
            });
        }
    }

    /// Have these notes. A draft among them stays one.
    pub(super) fn set_retro_notes(&mut self, text: &str) {
        if let Some(view) = &mut self.view.retro {
            view.work.notes = RetroNotes::parse(text);
            view.work.changed = true;
            view.selected_action = 0;
            self.has_texts_to_keep = true;
        }
    }

    /// `failure` is why the editor failed. The human may not be done with a draft then.
    pub(super) fn apply_retro_text(&mut self, text: &str, failure: Option<&str>) {
        self.set_retro_notes(text);
        if let Some(view) = &mut self.view.retro {
            view.work.unedited_draft &= failure.is_some();
            view.show_message(match failure {
                None => status_text!("notes updated, not written yet"),
                Some(why) => status_text!("your notes are here, e goes on from them: {}", why),
            });
        }
    }

    /// Have the planner backend draft the notes. It can take minutes, so the
    /// board stays usable and the overlay can be closed meanwhile.
    fn draft_retro(&mut self) {
        let Some(view) = &mut self.view.retro else {
            return;
        };
        if view.work.drafting {
            return;
        }
        view.work.drafting = true;
        view.message = None;
        let sprint_id = view.retro.sprint.id;
        let language = self.config.agent_language();
        let system = draft_system_prompt(&self.board, &view.retro, &view.work.notes, &language);
        let planner = self.config.sprint_planner.clone();
        let cwd = planner_cwd(&self.board);
        let tx = self.retro_tx.clone();
        std::thread::spawn(move || {
            let result = request_draft(&planner, &system, &cwd);
            let _ = tx.send((sprint_id, result.map_err(|error| format!("{error:#}"))));
        });
    }

    /// Take in what the planner has drafted, and also what came while the human was writing. Returns
    /// whether there was anything.
    pub(super) fn poll_retro_drafts(&mut self) -> bool {
        let mut drafted = Vec::new();
        if self.view.text_box.is_none() {
            drafted.append(&mut self.late_retro_drafts);
        }
        drafted.extend(self.retro_rx.try_iter());
        let any = !drafted.is_empty();
        for (sprint_id, result) in drafted {
            self.finish_retro_draft(sprint_id, result);
        }
        any
    }

    /// Save what the planner has drafted while the human writes in the editor, here or for a board
    /// that was left. Nothing else changes before the editor closes: what the human leaves in it can
    /// take the place of the notes as they are now.
    pub fn keep_drafts_beside_editor(&mut self) {
        for app in self.left.values_mut() {
            app.keep_drafts_beside_editor();
        }
        let drafted: Vec<RetroDrafted> = self.retro_rx.try_iter().collect();
        for drafted in drafted {
            self.late_draft_came(drafted);
        }
        self.keep_texts();
    }

    fn late_draft_came(&mut self, drafted: RetroDrafted) {
        self.has_texts_to_keep |= drafted.1.is_ok();
        self.late_retro_drafts.push(drafted);
    }

    fn finish_retro_draft(&mut self, sprint_id: i64, result: Result<RetroDraft, String>) {
        let is_writing = self.view.is_writing_notes();
        let open = self
            .view
            .retro
            .as_mut()
            .filter(|view| view.retro.sprint.id == sprint_id);
        let is_open = open.is_some();
        if is_open && is_writing {
            // The box has the notes from before, and Done would put them in place of these.
            self.late_draft_came((sprint_id, result));
            return;
        }
        let work = match open {
            Some(view) => {
                // These are not the notes any more that the human is asked about.
                view.asks_to_discard_notes &= result.is_err();
                &mut view.work
            }
            None => self.retro_work.entry(sprint_id).or_default(),
        };
        work.drafting = false;
        let failed = result.is_err();
        let message = match result {
            Ok(draft) => {
                work.add_draft(&draft);
                self.has_texts_to_keep = true;
                if is_open {
                    status_text!("draft added · edit it before you write the document")
                } else {
                    status_text!("the draft of the retrospective is ready · T to open it")
                }
            }
            Err(error) => status_text!("draft failed: {}", shortened(&error)),
        };
        if !is_open
            && self
                .retro_work
                .get(&sprint_id)
                .is_some_and(|work| !work.changed)
        {
            self.retro_work.remove(&sprint_id);
        }
        match &mut self.view.retro {
            Some(view) if is_open => view.show_message(message),
            _ => self.report(message, failed),
        }
    }

    /// Write the document and add the selected actions to the backlog. A draft
    /// goes through the editor first, or for a click through the Text Box: what is in the
    /// document is the human's.
    fn write_retro(&mut self, overwrite: bool) {
        let Some(view) = &mut self.view.retro else {
            return;
        };
        if view.work.unedited_draft {
            view.show_message(status_text!("edit the draft first, then write it"));
            self.edit_retro();
            return;
        }
        let sprint = view.retro.sprint.clone();
        let Some(path) = retro_doc_path(&self.board, &sprint) else {
            view.show_message(status_text!(
                "not written: the board has no repository root"
            ));
            return;
        };
        let result = write_retro(
            &mut self.store,
            &self.board,
            &sprint,
            &view.work.notes,
            &path,
            overwrite,
        );
        let shown = self.shown_path(&path);
        let Some(view) = &mut self.view.retro else {
            return;
        };
        match result {
            Ok(written) if written.outcome == DocumentOutcome::Kept => {
                view.existing = Some(shown);
                view.message = None;
            }
            Ok(written) => {
                view.work.notes.drop_selected();
                view.work.changed = false;
                view.selected_action = 0;
                self.has_texts_to_keep = true;
                let mut message = status_text!("wrote {}", shown);
                if !written.created.is_empty() {
                    let keys: Vec<&str> = written
                        .created
                        .iter()
                        .map(|item| item.key.as_str())
                        .collect();
                    let keys = keys.join(", ");
                    message.push(status_text!("added to the Product Backlog: {}", keys));
                    self.reload_requested = true;
                }
                self.refresh_retro(message);
            }
            Err(error) => {
                view.show_message(status_text!("write: {}", format_args!("{error:#}")));
            }
        }
    }

    fn keep_retro(&mut self) {
        let Some(view) = &self.view.retro else {
            return;
        };
        let held = self
            .store
            .record_scrum_event_held(view.retro.sprint.id, ScrumEvent::Retrospective);
        self.refresh_retro(match held {
            Ok(()) => status_text!("the document stays as it is and counts as held"),
            Err(error) => status_text!("write: {}", error),
        });
    }
}

#[cfg(test)]
mod tests {
    use std::time::{Duration, Instant};

    use crossterm::event::KeyModifiers;

    use super::*;
    use crate::config::{Config, unsaved_dir};
    use crate::service::retro::{ProposedAction, improvement_items};
    use crate::service::{EditedText, load_form_draft, remove_form_draft};
    use crate::store::Store;
    use crate::tui::app::targets::Target;
    use crate::tui::app::test_support::*;
    use crate::tui::app::text_box::TextBox;
    use crate::tui::app::view::Modal;

    fn press(app: &mut App, code: KeyCode) {
        app.handle_key(code, KeyModifiers::NONE);
    }

    /// `s1` is closed and its board has a repository.
    fn closed_app() -> (App, Sprint, tempfile::TempDir) {
        closed_app_called("demo")
    }

    /// The same with this name of the board.
    fn closed_app_called(slug: &str) -> (App, Sprint, tempfile::TempDir) {
        let repo = tempfile::tempdir().expect("tempdir");
        let mut store = Store::open_in_memory().expect("store");
        let board = store.get_or_create_board(slug, "Demo", None);
        let mut app = App::for_board(store, board.expect("board"), Config::default());
        app.board.repo_root = Some(repo.path().display().to_string());
        app.store
            .start_sprint(app.board.id, "s1", 7, Some("ship"))
            .expect("sprint");
        press(&mut app, KeyCode::Char('X'));
        press(&mut app, KeyCode::Char('y'));
        let sprint = app.store.last_closed_sprint(app.board.id).unwrap().unwrap();
        (app, sprint, repo)
    }

    fn held(app: &App, sprint: &Sprint) -> (bool, bool) {
        let sprint = app.store.sprint_by_id(sprint.id).unwrap().unwrap();
        (
            sprint.review_held_at.is_some(),
            sprint.retro_held_at.is_some(),
        )
    }

    fn work(app: &App) -> &RetroWork {
        &app.view.retro.as_ref().expect("retro").work
    }

    fn draft(app: &mut App, sprint: &Sprint, result: Result<RetroDraft, String>) {
        app.retro_tx.send((sprint.id, result)).unwrap();
        app.poll_start_results();
    }

    fn sample_draft() -> RetroDraft {
        RetroDraft {
            went_well: vec!["S-1 shipped".to_string()],
            to_improve: vec![],
            actions: vec!["Smaller items".to_string(), "Ask early".to_string()],
        }
    }

    #[test]
    fn closing_a_sprint_leads_through_the_review_to_the_retro() {
        let (mut app, sprint, repo) = closed_app();
        assert_eq!(app.view.active_modal(), Some(Modal::EventPrompt));

        press(&mut app, KeyCode::Char('y'));
        assert_eq!(app.view.active_modal(), Some(Modal::SprintReview));
        assert_eq!(held(&app, &sprint), (false, false));

        press(&mut app, KeyCode::Char('w'));
        assert!(repo.path().join("docs/review/s1.md").is_file());
        assert_eq!(held(&app, &sprint), (true, false));
        let prompt = app.view.event_prompt.as_ref().expect("asks for the retro");
        assert_eq!(prompt.event, ScrumEvent::Retrospective);
        assert_eq!(prompt.wrote.as_deref(), Some("docs/review/s1.md"));

        press(&mut app, KeyCode::Enter);
        assert_eq!(app.view.open_modals(), [Modal::Retro]);
        press(&mut app, KeyCode::Char('w'));
        assert!(repo.path().join("docs/retro/s1.md").is_file());
        assert_eq!(held(&app, &sprint), (true, true));
        press(&mut app, KeyCode::Esc);
        assert_eq!(app.view.active_modal(), None);
        assert!(app.retro_work.is_empty(), "everything is in the document");
    }

    #[test]
    fn both_steps_can_be_skipped_and_opened_later() {
        let (mut app, sprint, repo) = closed_app();
        press(&mut app, KeyCode::Char('n'));
        assert_eq!(app.view.active_modal(), None);

        // Skipping only the Review.
        app.ask_about_events(&sprint);
        press(&mut app, KeyCode::Char('s'));
        assert_eq!(app.view.active_modal(), Some(Modal::Retro));
        press(&mut app, KeyCode::Esc);

        // Leaving the Review without writing it.
        app.ask_about_events(&sprint);
        press(&mut app, KeyCode::Char('y'));
        press(&mut app, KeyCode::Esc);
        let prompt = app.view.event_prompt.as_ref().expect("asks for the retro");
        assert_eq!(prompt.wrote, None);
        press(&mut app, KeyCode::Esc);
        assert_eq!(app.view.active_modal(), None);
        assert_eq!(held(&app, &sprint), (false, false));
        assert!(!repo.path().join("docs").exists());

        // Opened by hand, the Review does not lead anywhere.
        press(&mut app, KeyCode::Char('I'));
        press(&mut app, KeyCode::Esc);
        assert_eq!(app.view.active_modal(), None);

        // The sprint on screen counts, not the one that started since.
        let next = app.store.start_sprint(app.board.id, "s2", 7, None).unwrap();
        for (viewed, name) in [
            (SprintView::Sprint(sprint.id), "s1"),
            (SprintView::Sprint(next.id), "s2"),
            (SprintView::All, "s2"),
        ] {
            app.view.sprint_view = viewed;
            press(&mut app, KeyCode::Char('T'));
            assert_eq!(app.view.retro.as_ref().unwrap().retro.sprint.name, name);
            press(&mut app, KeyCode::Char('T'));
            press(&mut app, KeyCode::Char('I'));
            let review = app.view.sprint_review.as_ref().unwrap();
            assert_eq!(review.review.sprint.name, name);
            press(&mut app, KeyCode::Char('I'));
        }
    }

    #[test]
    fn a_sprint_that_another_process_closed_is_asked_about_once() {
        let mut app = test_app();
        let start = |app: &mut App, name| {
            let sprint = app.store.start_sprint(app.board.id, name, 7, None).unwrap();
            app.reload();
            sprint
        };
        let sprint = start(&mut app, "s1");
        assert!(app.view.event_prompt.is_none());

        app.store.close_sprint(app.board.id).unwrap();
        app.reload();
        let prompt = app.view.event_prompt.as_ref().expect("asks");
        assert_eq!(prompt.sprint.id, sprint.id);
        press(&mut app, KeyCode::Esc);
        app.reload();
        assert!(app.view.event_prompt.is_none(), "once is enough");

        // A cancelled sprint has no Increment to review.
        start(&mut app, "s2");
        app.store
            .cancel_sprint(app.board.id, "goal obsolete")
            .unwrap();
        app.reload();
        assert!(app.view.event_prompt.is_none());
    }

    #[test]
    fn what_was_held_before_the_close_is_not_asked_for() {
        let mut app = test_app();
        let sprint = app.store.start_sprint(app.board.id, "s1", 7, None).unwrap();
        app.store
            .record_scrum_event_held(sprint.id, ScrumEvent::SprintReview)
            .unwrap();
        press(&mut app, KeyCode::Char('X'));
        press(&mut app, KeyCode::Char('y'));
        let prompt = app.view.event_prompt.take().expect("the retro is missing");
        assert_eq!(prompt.event, ScrumEvent::Retrospective);

        app.store
            .record_scrum_event_held(sprint.id, ScrumEvent::Retrospective)
            .unwrap();
        let sprint = app.store.sprint_by_id(sprint.id).unwrap().unwrap();
        app.ask_about_events(&sprint);
        assert!(app.view.event_prompt.is_none());
    }

    #[test]
    fn a_draft_reaches_the_document_only_through_the_editor() {
        let (mut app, sprint, repo) = closed_app();
        press(&mut app, KeyCode::Char('s'));
        draft(&mut app, &sprint, Ok(sample_draft()));
        assert_eq!(work(&app).notes.went_well, "- S-1 shipped");
        assert!(
            work(&app)
                .notes
                .actions
                .iter()
                .all(|action| !action.selected)
        );

        // Choose the second action, then try to write.
        press(&mut app, KeyCode::Tab);
        press(&mut app, KeyCode::Char(' '));
        press(&mut app, KeyCode::Char('w'));
        assert!(!repo.path().join("docs").exists(), "not without the human");
        let request = app.take_long_text_request().expect("editor");
        assert!(
            request
                .initial
                .contains("- [ ] Smaller items\n- [x] Ask early\n")
        );

        let text = request.initial.replace("S-1 shipped", "S-1 shipped early");
        app.apply_long_text(request.target, edited(&text));
        press(&mut app, KeyCode::Char('w'));

        let document = std::fs::read_to_string(repo.path().join("docs/retro/s1.md")).unwrap();
        assert!(document.contains("- S-1 shipped early\n"), "{document}");
        assert!(
            document.ends_with("- [ ] S-1 Ask early — Backlog\n- Smaller items\n"),
            "{document}"
        );
        let backlog = improvement_items(&app.store, app.board.id).unwrap();
        assert_eq!(backlog.len(), 1, "only the selected action");
        assert_eq!(
            work(&app).notes.actions,
            [ProposedAction {
                text: "Smaller items".to_string(),
                selected: false
            }]
        );
        assert!(app.reload_requested);
    }

    /// The mark of each action, and which one is selected.
    fn marks(app: &App) -> (Vec<bool>, usize) {
        let actions = work(app).notes.actions.iter();
        let marks = actions.map(|action| action.selected).collect();
        (marks, app.view.retro.as_ref().unwrap().selected_action)
    }

    #[test]
    fn two_clicks_choose_an_action_for_the_backlog_and_two_more_take_it_back() {
        let (mut app, sprint, repo) = closed_app();
        press(&mut app, KeyCode::Char('s'));
        draft(&mut app, &sprint, Ok(sample_draft()));
        app.view.retro.as_mut().unwrap().work.unedited_draft = false;
        press(&mut app, KeyCode::End);
        let at = cells_of(&app, Target::Entry(1), 80)[0];
        let start = Instant::now();
        for (time, is_marked) in [(0, true), (1000, false), (2000, true)] {
            let start = start + Duration::from_millis(time);
            click_on(&mut app, SCREEN, at, start);
            assert_eq!(marks(&app), (vec![false, !is_marked], 1), "{time}");
            click_on(&mut app, SCREEN, at, start + Duration::from_millis(100));
            assert_eq!(marks(&app), (vec![false, is_marked], 1), "{time}");
        }
        press(&mut app, KeyCode::Char('w'));
        let backlog = improvement_items(&app.store, app.board.id).unwrap();
        let titles: Vec<_> = backlog.iter().map(|item| item.title.as_str()).collect();
        assert_eq!(titles, ["Ask early"]);

        // The document exists now, so the next time it asks before anything else.
        let before = work(&app).notes.actions.clone();
        press(&mut app, KeyCode::Char('w'));
        assert!(app.view.retro.as_ref().unwrap().existing.is_some());
        for time in [3000, 3100] {
            let time = start + Duration::from_millis(time);
            assert!(!click_on(&mut app, SCREEN, at, time), "it asks first");
        }
        assert!(app.view.retro.as_ref().unwrap().existing.is_some());
        assert_eq!(work(&app).notes.actions, before);
        assert!(repo.path().join("docs/retro/s1.md").exists());
    }

    /// The planner takes its time, so a draft can come in at any moment.
    #[test]
    fn a_draft_between_two_clicks_does_not_have_the_second_one_mark_another_action() {
        let action = |text: &str, selected| ProposedAction {
            text: text.to_string(),
            selected,
        };
        let (mut app, sprint, _repo) = closed_app();
        press(&mut app, KeyCode::Char('s'));
        draft(&mut app, &sprint, Ok(sample_draft()));
        press(&mut app, KeyCode::End);
        let at = cells_of(&app, Target::Entry(1), 80)[0];
        let start = Instant::now();
        let soon = start + Duration::from_millis(100);

        // It adds to the actions, so the one that the human has clicked on is still there.
        click_on(&mut app, SCREEN, at, start);
        let more = RetroDraft {
            actions: vec!["Write it down".to_string()],
            ..sample_draft()
        };
        draft(&mut app, &sprint, Ok(more));
        assert_eq!(marks(&app), (vec![false; 3], 1));
        click_on(&mut app, SCREEN, at, soon);
        assert_eq!(marks(&app), (vec![false, true, false], 1));

        // Whatever else becomes of them, only that one could get a mark.
        for (second, actions) in (1..).zip([
            vec![action("Smaller items", false), action("Test more", false)],
            vec![action("Ask early", false), action("Smaller items", false)],
            vec![action("Smaller items", false), action("Ask early", true)],
            vec![action("Test more", false)],
            vec![],
        ]) {
            let later = Duration::from_secs(second);
            app.view.retro.as_mut().unwrap().work.notes.actions =
                vec![action("Smaller items", false), action("Ask early", false)];
            press(&mut app, KeyCode::End);
            let at = cells_of(&app, Target::Entry(1), 80)[0];
            click_on(&mut app, SCREEN, at, start + later);
            app.view.retro.as_mut().unwrap().work.notes.actions = actions.clone();
            click_on(&mut app, SCREEN, at, soon + later);
            assert_eq!(work(&app).notes.actions, actions);
        }
    }

    /// A tap on the hint that says this.
    fn tap(app: &mut App, does: &str, now: &mut Instant) {
        *now += Duration::from_secs(1);
        let hints = hints_on(app, SCREEN);
        let does = does.replace(' ', "");
        let hint = hints.iter().find(|hint| hint.does == does);
        let x = hint.unwrap_or_else(|| panic!("{does}: {hints:?}")).middle();
        click_on(app, SCREEN, (x, SCREEN.height - 1), *now);
    }

    fn text_box(app: &App) -> Option<&str> {
        app.view.text_box.as_ref().map(TextBox::text)
    }

    /// In the editor nobody can write without a keyboard.
    #[test]
    fn a_click_opens_the_notes_in_the_text_box_and_the_key_in_the_editor() {
        for (key, hint, with_draft) in [
            ('e', "Edit", false),
            ('e', "Edit", true),
            ('w', "Write", true),
        ] {
            let case = format!("{key}, {with_draft}");
            let open = || {
                let (mut app, sprint, repo) = closed_app();
                press(&mut app, KeyCode::Char('s'));
                if with_draft {
                    draft(&mut app, &sprint, Ok(sample_draft()));
                }
                (app, repo)
            };
            let (mut app, _repo) = open();
            press(&mut app, KeyCode::Char(key));
            assert_eq!(text_box(&app), None, "{case}");
            let request = app.take_long_text_request().expect("editor");
            assert!(
                request.initial.starts_with("<!--\nEdit the notes."),
                "{case}"
            );
            let notes = RetroNotes::parse(&request.initial);

            let (mut app, repo) = open();
            tap(&mut app, hint, &mut Instant::now());
            assert!(app.take_long_text_request().is_none(), "{case}");
            assert_eq!(app.view.click_question, None, "{case}");
            let shown = text_box(&app).expect("the text box");
            assert!(shown.starts_with("## What went well\n"), "{case}: {shown}");
            assert_eq!(RetroNotes::parse(shown), notes, "{case}");
            assert!(!repo.path().join("docs").exists(), "{case}");
        }
    }

    #[test]
    fn a_draft_reaches_the_document_through_the_text_box_as_well() {
        for (typed, expected) in [(" early", "- S-1 shipped early\n"), ("", "- S-1 shipped\n")] {
            let (mut app, sprint, repo) = closed_app();
            let now = &mut Instant::now();
            press(&mut app, KeyCode::Char('s'));
            draft(&mut app, &sprint, Ok(sample_draft()));
            let path = repo.path().join("docs/retro/s1.md");

            // Who only looks at it and goes back has not decided yet.
            tap(&mut app, "Write", now);
            tap(&mut app, "Discard", now);
            assert_eq!(app.view.active_modal(), Some(Modal::Retro));
            assert!(work(&app).unedited_draft);

            tap(&mut app, "Write", now);
            // It goes on behind the first entry.
            app.handle_paste(typed);
            tap(&mut app, "Done", now);
            assert!(!work(&app).unedited_draft && !path.exists());
            tap(&mut app, "Write", now);
            assert!(app.view.click_question.is_some(), "only the usual question");
            press(&mut app, KeyCode::Char('y'));
            let document = std::fs::read_to_string(&path).expect("the document");
            assert!(document.contains(expected), "{document}");
        }
    }

    #[test]
    fn notes_that_nobody_has_changed_in_the_text_box_are_not_waiting_for_a_document() {
        let (mut app, _sprint, _repo) = closed_app();
        let now = &mut Instant::now();
        press(&mut app, KeyCode::Char('s'));
        for button in ["Done", "Discard"] {
            tap(&mut app, "Edit", now);
            tap(&mut app, button, now);
            assert!(!work(&app).changed, "{button}");
        }
        press(&mut app, KeyCode::Esc);
        assert!(app.retro_work.is_empty());
    }

    #[test]
    fn the_editor_goes_on_with_the_notes_in_the_text_box_and_a_draft_stays_one() {
        let (mut app, sprint, _repo) = closed_app();
        press(&mut app, KeyCode::Char('s'));
        draft(&mut app, &sprint, Ok(sample_draft()));
        app.open_text_box(TextTarget::Retro);
        app.handle_paste(" early");
        app.handle_key(KeyCode::Char('e'), KeyModifiers::CONTROL);
        assert_eq!(text_box(&app), None);
        let request = app.take_long_text_request().expect("editor");
        assert_eq!(request.target, TextTarget::Retro);
        // As if the key had opened it.
        assert!(request.initial.starts_with("<!--\nEdit the notes."));
        assert!(request.initial.contains("- S-1 shipped early\n"));
        // The editor may still fail.
        assert_eq!(work(&app).notes.went_well, "- S-1 shipped early");
        assert!(work(&app).unedited_draft);
        app.apply_long_text(request.target, edited(&request.initial));
        assert!(!work(&app).unedited_draft);
    }

    /// The board goes on while the human writes, so the planner can be done at any moment.
    #[test]
    fn a_draft_that_arrives_while_the_notes_are_in_the_text_box_replaces_nothing() {
        for (button, mine) in [("Done", true), ("Discard", false), ("Open in editor", true)] {
            let (mut app, sprint, _repo) = closed_app();
            let now = &mut Instant::now();
            press(&mut app, KeyCode::Char('s'));
            app.view.retro.as_mut().unwrap().work.drafting = true;
            tap(&mut app, "Edit", now);
            app.handle_paste("mine");
            let before = text_box(&app).expect("the text box").to_string();
            draft(&mut app, &sprint, Ok(sample_draft()));
            assert_eq!(text_box(&app), Some(before.as_str()));
            assert!(work(&app).notes.actions.is_empty(), "{button}: not yet");

            tap(&mut app, button, now);
            match button {
                // It asks first.
                "Discard" => press(&mut app, KeyCode::Esc),
                "Open in editor" => {
                    press(&mut app, KeyCode::Char('y'));
                    let request = app.take_long_text_request().expect("editor");
                    app.apply_long_text(request.target, edited(&request.initial));
                }
                _ => {}
            }
            app.poll_start_results();
            let expected = if mine {
                "- mine\n- S-1 shipped"
            } else {
                "- S-1 shipped"
            };
            assert_eq!(work(&app).notes.went_well, expected, "{button}");
            assert_eq!(work(&app).notes.actions.len(), 2, "{button}");
            assert!(
                work(&app).unedited_draft && !work(&app).drafting,
                "{button}"
            );
            assert!(!app.poll_start_results(), "{button}: only once");
        }
    }

    /// The board ends without a word at each of these moments, and is opened again.
    #[test]
    fn notes_are_still_there_after_a_crash_until_they_are_in_the_document() {
        // A name of its own, because all tests share the directory for what is not submitted.
        let slug = format!("s410-crash-{}", std::process::id());
        let (mut app, sprint, _repo) = closed_app_called(&slug);
        let board = app.board.clone();
        let kept = || load_form_draft(&unsaved_dir(), &board, &drafts::retro_key(sprint.id));
        let _ = remove_form_draft(&unsaved_dir(), &board, &drafts::retro_key(sprint.id));
        let again = || {
            let (mut app, _, repo) = closed_app_called(&slug);
            press(&mut app, KeyCode::Char('s'));
            (app, repo)
        };

        // While they are being written.
        press(&mut app, KeyCode::Char('s'));
        app.open_text_box(TextTarget::Retro);
        app.keep_texts();
        assert_eq!(kept(), None, "nothing is written yet");
        app.handle_paste("重试，\n- more");
        app.keep_texts();
        drop(app);
        let (mut app, _repo) = again();
        assert_eq!(work(&app).notes.went_well, "- 重试，\n- more");

        // What is discarded is not there again, but what was there before is.
        app.open_text_box(TextTarget::Retro);
        app.handle_paste("?");
        app.text_kept_at = None;
        app.keep_texts();
        assert!(kept().expect("a draft").to_string().contains("重试，?"));
        press(&mut app, KeyCode::Esc);
        press(&mut app, KeyCode::Esc);
        app.keep_texts();
        drop(app);
        let (mut app, _repo) = again();
        assert_eq!(work(&app).notes.went_well, "- 重试，\n- more");

        // After Done, and with the overlay closed. The draft is still not the human's.
        app.open_text_box(TextTarget::Retro);
        app.handle_paste("!");
        app.handle_key(KeyCode::Char('s'), KeyModifiers::CONTROL);
        draft(&mut app, &sprint, Ok(sample_draft()));
        press(&mut app, KeyCode::Char(' '));
        press(&mut app, KeyCode::Esc);
        app.keep_texts();
        app.save_drafts();
        drop(app);
        let (mut app, repo) = again();
        assert_eq!(
            work(&app).notes.went_well,
            "- 重试，!\n- more\n- S-1 shipped"
        );
        assert!(work(&app).unedited_draft && work(&app).changed);
        assert_eq!(marks(&app), (vec![true, false], 0));

        // Once they are in the document, that is where they come from.
        press(&mut app, KeyCode::Char('e'));
        let request = app.take_long_text_request().expect("editor");
        app.apply_long_text(request.target, edited(&request.initial));
        press(&mut app, KeyCode::Char('w'));
        assert!(repo.path().join("docs/retro/s1.md").exists());
        app.keep_texts();
        assert_eq!(kept(), None);
    }

    /// The planner is done while the human writes, and the board ends before the Text Box closes or
    /// soon after that.
    #[test]
    fn a_draft_that_arrives_while_the_notes_are_written_is_there_once_after_a_crash() {
        // A name of its own, because all tests share the directory for what is not submitted.
        let slug = format!("s412-late-{}", std::process::id());
        type End = fn(&mut App);
        let ends: [(&str, &str, &str, End); 6] = [
            ("nothing written", "", "", |app| app.keep_texts()),
            ("a crash", "mine", "- mine\n", |app| app.keep_texts()),
            ("more written", "mine", "- mine\n- more\n", |app| {
                app.keep_texts();
                app.handle_paste("\n- more");
                app.text_kept_at = None;
                app.keep_texts();
            }),
            ("quit", "mine", "- mine\n", |app| app.save_drafts()),
            ("the box has closed", "mine", "- mine\n", |app| {
                app.keep_texts();
                app.handle_key(KeyCode::Char('s'), KeyModifiers::CONTROL);
                app.poll_start_results();
                app.keep_texts();
            }),
            (
                "quit before the draft is added",
                "mine",
                "- mine\n",
                |app| {
                    app.handle_key(KeyCode::Char('s'), KeyModifiers::CONTROL);
                    press(app, KeyCode::Esc);
                    app.save_drafts();
                },
            ),
        ];
        for (case, typed, mine, end) in ends {
            let (mut app, sprint, _repo) = closed_app_called(&slug);
            let (board, key) = (app.board.clone(), drafts::retro_key(sprint.id));
            let _ = remove_form_draft(&unsaved_dir(), &board, &key);
            press(&mut app, KeyCode::Char('s'));
            app.view.retro.as_mut().unwrap().work.drafting = true;
            app.open_text_box(TextTarget::Retro);
            app.handle_paste(typed);
            draft(&mut app, &sprint, Ok(sample_draft()));
            end(&mut app);
            drop(app);

            let (mut app, _, _repo) = closed_app_called(&slug);
            press(&mut app, KeyCode::Char('s'));
            let notes = &work(&app).notes;
            assert_eq!(notes.went_well, format!("{mine}- S-1 shipped"), "{case}");
            assert_eq!(notes.actions.len(), 2, "{case}");
            assert!(work(&app).unedited_draft && !work(&app).drafting, "{case}");
            assert!(!app.poll_start_results(), "{case}: nothing is left to add");
            let _ = remove_form_draft(&unsaved_dir(), &board, &key);
        }
    }

    /// The editor has the terminal, and the board can only save what the planner sends.
    #[test]
    fn a_draft_that_arrives_while_the_editor_is_open_is_saved_and_added_once() {
        let slug = format!("s413-editor-{}", std::process::id());
        // With `e`, and from the Text Box.
        for from_box in [false, true] {
            let (mut app, sprint, _repo) = closed_app_called(&slug);
            let (board, key) = (app.board.clone(), drafts::retro_key(sprint.id));
            let kept = || load_form_draft(&unsaved_dir(), &board, &key).map(|it| it.to_string());
            let _ = remove_form_draft(&unsaved_dir(), &board, &key);
            press(&mut app, KeyCode::Char('s'));
            app.apply_long_text(TextTarget::Retro, edited("- mine"));
            app.view.retro.as_mut().unwrap().work.drafting = true;
            if from_box {
                app.open_text_box(TextTarget::Retro);
                app.handle_key(KeyCode::Char('e'), KeyModifiers::CONTROL);
            } else {
                press(&mut app, KeyCode::Char('e'));
            }
            app.keep_texts();
            let request = app.take_long_text_request().expect("the editor");

            app.keep_drafts_beside_editor();
            assert!(!kept().expect("the notes").contains("shipped"));
            app.retro_tx.send((sprint.id, Ok(sample_draft()))).unwrap();
            app.keep_drafts_beside_editor();
            let both = "- mine\\n- S-1 shipped\\n";
            assert!(kept().expect("the notes").contains(both), "{from_box}");
            // Nothing else changes while the editor has the notes.
            app.keep_drafts_beside_editor();
            assert_eq!(work(&app).notes.went_well, "- mine");

            // After a crash, they go on from there.
            let (mut again, ..) = closed_app_called(&slug);
            press(&mut again, KeyCode::Char('s'));
            assert_eq!(work(&again).notes.went_well, "- mine\n- S-1 shipped");
            assert!(work(&again).unedited_draft);

            let written = request.initial.replace("- mine", "- mine\n- more");
            app.apply_long_text(request.target, edited(&written));
            assert!(app.poll_start_results());
            assert_eq!(work(&app).notes.went_well, "- mine\n- more\n- S-1 shipped");
            assert!(work(&app).unedited_draft && !work(&app).drafting);
            assert!(!app.poll_start_results(), "nothing is left to add");
            app.keep_texts();
            let kept = kept().expect("the notes");
            assert_eq!(kept.matches("S-1 shipped").count(), 1, "{kept}");
            let _ = remove_form_draft(&unsaved_dir(), &board, &key);
        }
    }

    /// The human writes something else meanwhile, and hears of the draft after that.
    #[test]
    fn a_draft_that_arrives_while_the_editor_has_another_text_is_saved_too() {
        let slug = format!("s413-other-{}", std::process::id());
        let (mut app, sprint, _repo) = closed_app_called(&slug);
        let (board, key) = (app.board.clone(), drafts::retro_key(sprint.id));
        let kept = || load_form_draft(&unsaved_dir(), &board, &key);
        press(&mut app, KeyCode::Char('s'));
        app.view.retro.as_mut().unwrap().work.drafting = true;
        press(&mut app, KeyCode::Esc);
        press(&mut app, KeyCode::Char('n'));
        app.retro_tx.send((sprint.id, Ok(sample_draft()))).unwrap();
        app.keep_drafts_beside_editor();
        assert!(kept().expect("the draft").to_string().contains("shipped"));

        press(&mut app, KeyCode::Esc);
        assert!(app.poll_start_results());
        let status = &app.view.status;
        assert!(status.contains("T to open it"), "{status}");
        press(&mut app, KeyCode::Char('T'));
        assert_eq!(work(&app).notes.went_well, "- S-1 shipped");
        let _ = remove_form_draft(&unsaved_dir(), &board, &key);

        // There is nothing to save if the planner has failed, but the human hears of that as well.
        app.view.retro.as_mut().unwrap().work = RetroWork::default();
        let failed = (sprint.id, Err("timed out".to_string()));
        app.retro_tx.send(failed).unwrap();
        app.keep_drafts_beside_editor();
        assert_eq!(kept(), None);
        app.poll_start_results();
        let message = app.view.retro.as_ref().unwrap().message.as_deref();
        assert_eq!(message, Some("draft failed: timed out"));
    }

    /// `s1` has a document with these notes, and others that are not in there.
    fn app_with_unwritten_notes(slug: &str) -> (App, Sprint, tempfile::TempDir) {
        let (mut app, sprint, repo) = closed_app_called(slug);
        let path = repo.path().join("docs/retro/s1.md");
        std::fs::create_dir_all(path.parent().unwrap()).unwrap();
        let text = "# Retrospective · s1\n\n## What went well\n\n- by hand\n";
        std::fs::write(&path, text).unwrap();
        press(&mut app, KeyCode::Char('s'));
        app.apply_long_text(TextTarget::Retro, edited("- mine"));
        (app, sprint, repo)
    }

    fn asks_to_discard(app: &App) -> bool {
        app.view.retro.as_ref().unwrap().asks_to_discard_notes
    }

    #[test]
    fn discarded_notes_make_room_for_those_of_the_document() {
        let slug = format!("s412-discard-{}", std::process::id());
        let (mut app, sprint, repo) = app_with_unwritten_notes(&slug);
        let key = drafts::retro_key(sprint.id);
        let board = app.board.clone();
        let kept = || load_form_draft(&unsaved_dir(), &board, &key);
        // The document stays, and so do the notes.
        press(&mut app, KeyCode::Char('w'));
        press(&mut app, KeyCode::Char('k'));
        app.keep_texts();
        assert!(kept().is_some());

        // Nothing but yes discards them.
        for no in [KeyCode::Char('n'), KeyCode::Char('q'), KeyCode::Esc] {
            press(&mut app, KeyCode::Char('x'));
            assert!(asks_to_discard(&app), "{no:?}");
            for other in ['x', 'w', 'e', 'd', ' ', 'T'] {
                press(&mut app, KeyCode::Char(other));
                assert!(asks_to_discard(&app), "{other}");
            }
            press(&mut app, no);
            assert!(!asks_to_discard(&app), "{no:?}");
            assert_eq!(work(&app).notes.went_well, "- mine", "{no:?}");
        }
        assert!(app.take_long_text_request().is_none());

        press(&mut app, KeyCode::Char('x'));
        press(&mut app, KeyCode::Char('y'));
        assert_eq!(work(&app).notes.went_well, "- by hand");
        assert!(!work(&app).changed);
        let message = app.view.retro.as_ref().unwrap().message.as_deref();
        let expected = "your notes are discarded · these are the notes in the document";
        assert_eq!(message, Some(expected));
        app.keep_texts();
        assert_eq!(kept(), None);
        // There is nothing more to discard.
        press(&mut app, KeyCode::Char('x'));
        assert!(!asks_to_discard(&app));
        press(&mut app, KeyCode::Esc);
        assert!(app.retro_work.is_empty());
        app.open_retro(&sprint);
        assert_eq!(work(&app).notes.went_well, "- by hand");

        // Without a document there are no notes then.
        std::fs::remove_file(repo.path().join("docs/retro/s1.md")).unwrap();
        app.apply_long_text(TextTarget::Retro, edited("- mine"));
        press(&mut app, KeyCode::Char('x'));
        press(&mut app, KeyCode::Char('y'));
        assert_eq!(work(&app).notes, RetroNotes::default());
        let message = app.view.retro.as_ref().unwrap().message.as_deref();
        assert_eq!(message, Some("your notes are discarded"));
    }

    /// The human has agreed to discard what was there when the board asked.
    #[test]
    fn a_draft_that_arrives_takes_back_the_question_whether_to_discard_the_notes() {
        let slug = format!("s412-question-{}", std::process::id());
        let (mut app, sprint, _repo) = app_with_unwritten_notes(&slug);
        app.view.retro.as_mut().unwrap().work.drafting = true;
        press(&mut app, KeyCode::Char('x'));
        draft(&mut app, &sprint, Ok(sample_draft()));
        assert!(!asks_to_discard(&app));
        press(&mut app, KeyCode::Char('y'));
        assert_eq!(work(&app).notes.went_well, "- mine\n- S-1 shipped");

        // What the planner drafts after the answer is added to what is there then.
        app.view.retro.as_mut().unwrap().work.drafting = true;
        press(&mut app, KeyCode::Char('x'));
        draft(&mut app, &sprint, Err("timed out".to_string()));
        assert!(asks_to_discard(&app), "the notes are the same");
        app.view.retro.as_mut().unwrap().work.drafting = true;
        press(&mut app, KeyCode::Char('y'));
        assert!(work(&app).drafting && !work(&app).unedited_draft);
        assert_eq!(work(&app).notes.went_well, "- by hand");
        draft(&mut app, &sprint, Ok(sample_draft()));
        assert_eq!(work(&app).notes.went_well, "- by hand\n- S-1 shipped");
    }

    /// Otherwise nobody would get back to what the document has.
    #[test]
    fn who_deletes_all_notes_gets_those_of_the_document_the_next_time() {
        let slug = format!("s410-deleted-{}", std::process::id());
        let (mut app, sprint, repo) = closed_app_called(&slug);
        let path = repo.path().join("docs/retro/s1.md");
        std::fs::create_dir_all(path.parent().unwrap()).unwrap();
        let text = "# Retrospective · s1\n\n## What went well\n\n- by hand\n";
        std::fs::write(&path, text).unwrap();
        press(&mut app, KeyCode::Char('s'));
        app.apply_long_text(TextTarget::Retro, edited("- mine"));
        app.keep_texts();
        press(&mut app, KeyCode::Esc);
        app.open_retro(&sprint);
        assert_eq!(work(&app).notes.went_well, "- mine");

        app.apply_long_text(TextTarget::Retro, edited(""));
        app.keep_texts();
        press(&mut app, KeyCode::Esc);
        assert!(app.retro_work.is_empty());
        app.open_retro(&sprint);
        assert_eq!(work(&app).notes.went_well, "- by hand");
    }

    #[test]
    fn notes_stay_when_the_editor_fails_but_a_draft_is_not_the_humans_yet() {
        let (mut app, sprint, repo) = closed_app();
        press(&mut app, KeyCode::Char('s'));
        draft(&mut app, &sprint, Ok(sample_draft()));
        press(&mut app, KeyCode::Char('e'));
        let request = app.take_long_text_request().expect("editor");
        let failed = EditedText {
            text: request.initial.replace("S-1 shipped", "S-1 shipped early"),
            failure: Some("editor exited with signal: 9".to_string()),
        };
        app.apply_long_text(request.target, failed);
        let message = app.view.retro.as_ref().unwrap().message.as_deref();
        assert_eq!(
            message,
            Some("your notes are here, e goes on from them: editor exited with signal: 9")
        );

        // Writing them takes another look, which goes on from there.
        press(&mut app, KeyCode::Char('w'));
        assert!(!repo.path().join("docs").exists());
        let request = app.take_long_text_request().expect("editor");
        assert!(request.initial.contains("- S-1 shipped early\n"));
        app.apply_long_text(request.target, edited(&request.initial));
        press(&mut app, KeyCode::Char('w'));
        assert!(repo.path().join("docs/retro/s1.md").exists());
    }

    #[test]
    fn a_draft_that_arrives_later_waits_for_the_human() {
        let (mut app, sprint, _repo) = closed_app();
        press(&mut app, KeyCode::Char('s'));
        app.view.retro.as_mut().unwrap().work.drafting = true;
        press(&mut app, KeyCode::Esc);

        draft(&mut app, &sprint, Ok(sample_draft()));
        assert!(
            app.view.status.contains("T to open it"),
            "{}",
            app.view.status
        );
        press(&mut app, KeyCode::Char('T'));
        assert!(work(&app).unedited_draft && !work(&app).drafting);
        assert_eq!(work(&app).notes.actions.len(), 2);

        // A failure leaves the notes alone.
        draft(&mut app, &sprint, Err("timed out".to_string()));
        assert_eq!(work(&app).notes.actions.len(), 2);
        let message = app.view.retro.as_ref().unwrap().message.as_deref();
        assert_eq!(message, Some("draft failed: timed out"));
    }

    #[test]
    fn a_failed_draft_of_a_closed_overlay_leaves_nothing_behind() {
        let (mut app, sprint, _repo) = closed_app();
        press(&mut app, KeyCode::Char('s'));
        app.view.retro.as_mut().unwrap().work.drafting = true;
        press(&mut app, KeyCode::Esc);
        draft(&mut app, &sprint, Err("timed out".to_string()));
        assert!(app.view.status_is_error);
        assert!(app.retro_work.is_empty());
    }

    #[test]
    fn an_existing_retro_is_only_replaced_on_request() {
        let (mut app, sprint, repo) = closed_app();
        let path = repo.path().join("docs/retro/s1.md");
        std::fs::create_dir_all(path.parent().unwrap()).unwrap();
        let text = "# Retrospective · s1\n\n## What went well\n\n- by hand\n";
        std::fs::write(&path, text).unwrap();
        press(&mut app, KeyCode::Char('s'));
        assert_eq!(work(&app).notes.went_well, "- by hand");

        for answer in [KeyCode::Esc, KeyCode::Char('k')] {
            assert_eq!(held(&app, &sprint), (false, false));
            press(&mut app, KeyCode::Char('w'));
            let existing = app.view.retro.as_ref().unwrap().existing.as_deref();
            assert_eq!(existing, Some("docs/retro/s1.md"));
            press(&mut app, answer);
            assert_eq!(std::fs::read_to_string(&path).unwrap(), text);
        }
        assert_eq!(held(&app, &sprint), (false, true), "kept on purpose");

        press(&mut app, KeyCode::Char('w'));
        press(&mut app, KeyCode::Char('y'));
        let document = std::fs::read_to_string(&path).unwrap();
        assert!(document.contains("## Time in each stage"), "{document}");
        assert!(document.contains("- by hand"), "{document}");
    }

    #[test]
    fn an_existing_review_is_only_replaced_on_request() {
        let (mut app, sprint, repo) = closed_app();
        let path = repo.path().join("docs/review/s1.md");
        std::fs::create_dir_all(path.parent().unwrap()).unwrap();
        std::fs::write(&path, "by hand").unwrap();
        press(&mut app, KeyCode::Char('y'));

        press(&mut app, KeyCode::Char('w'));
        press(&mut app, KeyCode::Char('n'));
        assert_eq!(app.view.active_modal(), Some(Modal::SprintReview));
        assert_eq!(held(&app, &sprint), (false, false));

        press(&mut app, KeyCode::Char('w'));
        press(&mut app, KeyCode::Char('k'));
        assert_eq!(std::fs::read_to_string(&path).unwrap(), "by hand");
        assert_eq!(held(&app, &sprint), (true, false));
        assert_eq!(app.view.active_modal(), Some(Modal::EventPrompt));

        press(&mut app, KeyCode::Esc);
        press(&mut app, KeyCode::Char('I'));
        press(&mut app, KeyCode::Char('w'));
        press(&mut app, KeyCode::Char('y'));
        let document = std::fs::read_to_string(&path).unwrap();
        assert!(document.starts_with("# Sprint Review · s1"), "{document}");
    }

    #[test]
    fn a_failed_undo_is_shown_with_both_reasons_and_keeps_the_notes() {
        let repo = tempfile::tempdir().expect("tempdir");
        let db = repo.path().join("scrum.db");
        let mut store = Store::open(&db).expect("store");
        let board = store
            .get_or_create_board("demo", "Demo", Some(repo.path()))
            .expect("board");
        let sprint = store
            .start_sprint(board.id, "s1", 7, Some("ship"))
            .expect("sprint");
        store.close_sprint(board.id).expect("close");
        let sprint = store.sprint_by_id(sprint.id).unwrap().unwrap();
        let mut app = App::for_board(store, board, crate::config::Config::default());
        app.reload();
        app.open_retro(&sprint);
        // Its place is a directory, so writing the document fails after the board changed.
        let path = repo.path().join("docs/retro/s1.md");
        std::fs::create_dir_all(&path).unwrap();
        let actions = vec![
            ProposedAction {
                text: "Write more tests".to_string(),
                selected: true,
            },
            ProposedAction {
                text: "Review daily".to_string(),
                selected: true,
            },
            ProposedAction {
                text: "Keep notes".to_string(),
                selected: true,
            },
        ];
        {
            let work = &mut app.view.retro.as_mut().unwrap().work;
            work.notes.actions = actions.clone();
            work.changed = true;
        }
        rusqlite::Connection::open(&db)
            .expect("database")
            .execute_batch(
                "CREATE TRIGGER refuse_undo BEFORE DELETE ON item
                 WHEN OLD.external_ref LIKE 'retro:%'
                 BEGIN SELECT RAISE(ABORT, 'undo refused'); END",
            )
            .expect("trigger");

        press(&mut app, KeyCode::Char('w'));
        assert!(
            app.view.retro.as_ref().unwrap().existing.is_some(),
            "asks before replacing"
        );
        press(&mut app, KeyCode::Char('y'));

        let view = app.view.retro.as_ref().expect("retro stays open");
        let message = view.message.as_deref().expect("why it failed");
        assert!(message.contains("write"), "{message}");
        assert!(message.contains("os error"), "{message}");
        assert!(message.contains("undo refused"), "{message}");
        assert!(message.contains("S-1"), "{message}");
        assert!(message.contains("S-3"), "{message}");
        assert!(message.contains("Keep notes"), "{message}");
        assert!(message.contains("recorded as held"), "{message}");
        assert!(message.contains("Retrospective of sprint s1"), "{message}");
        assert!(message.contains("Product Backlog"), "{message}");
        assert_eq!(view.work.notes.actions, actions);

        // The whole message is readable on the screen at common terminal widths.
        for width in [120, 160, 200] {
            let rows = shown_on(&app, ratatui::layout::Rect::new(0, 0, width, 40));
            let visible = rows
                .replace('│', " ")
                .split_whitespace()
                .collect::<Vec<_>>()
                .join(" ");
            for expected in [
                "write",
                "os error",
                "undo refused",
                "S-1",
                "S-3",
                "Keep notes",
                "recorded as held",
                "Retrospective of sprint s1",
                "Product Backlog",
            ] {
                assert!(
                    visible.contains(expected),
                    "{width} columns, {expected}:\n{rows}"
                );
            }
        }
        let held = app.store.sprint_by_id(sprint.id).unwrap().unwrap();
        assert!(held.retro_held_at.is_some());
        for (key, title) in [("S-1", "Write more tests"), ("S-3", "Keep notes")] {
            let item = app.store.get_item(app.board.id, key).unwrap().unwrap();
            assert_eq!(item.title, title);
        }
        assert!(path.is_dir());

        // Closing and opening the Retrospective again keeps the notes and their marks.
        press(&mut app, KeyCode::Esc);
        app.open_retro(&sprint);
        let reopened = app.view.retro.as_ref().expect("retro reopens");
        assert_eq!(reopened.work.notes.actions, actions);
    }

    /// What the board shows, with borders and line breaks flattened for checking.
    fn readable(app: &App, width: u16, height: u16) -> String {
        shown_on(app, ratatui::layout::Rect::new(0, 0, width, height))
            .replace('│', " ")
            .split_whitespace()
            .collect::<Vec<_>>()
            .join(" ")
    }

    #[test]
    fn messages_stay_visible_when_the_retrospective_was_scrolled_down() {
        let (mut app, _sprint, _repo) = closed_app();
        press(&mut app, KeyCode::Char('s'));
        let actions = (1..=12)
            .map(|number| ProposedAction {
                text: format!("Action number {number} with a little more text"),
                selected: false,
            })
            .collect::<Vec<_>>();
        {
            let view = app.view.retro.as_mut().expect("retro");
            view.work.notes.actions = actions;
            view.work.changed = true;
            view.selected_action = 11;
            view.show_action.set(true);
        }
        // The human chose an action at the bottom and scrolled there.
        press(&mut app, KeyCode::Char(' '));
        press(&mut app, KeyCode::End);
        press(&mut app, KeyCode::Char('w'));
        assert_eq!(app.view.retro.as_ref().unwrap().scroll.get(), 0);
        let written = readable(&app, 120, 24);
        assert!(written.contains("wrote docs/retro/s1.md"), "{written}");
        assert!(
            written.contains("added to the Product Backlog"),
            "{written}"
        );

        app.view.retro.as_mut().unwrap().scroll.set(u16::MAX);
        press(&mut app, KeyCode::Char('r'));
        let refreshed = readable(&app, 120, 24);
        assert!(refreshed.contains("retrospective refreshed"), "{refreshed}");

        app.view.retro.as_mut().unwrap().scroll.set(u16::MAX);
        press(&mut app, KeyCode::Char('w'));
        assert!(app.view.retro.as_ref().unwrap().existing.is_some());
        press(&mut app, KeyCode::Char('k'));
        let kept = readable(&app, 120, 24);
        assert!(
            kept.contains("the document stays as it is and counts as held"),
            "{kept}"
        );

        app.view.retro.as_mut().unwrap().scroll.set(u16::MAX);
        app.apply_retro_text("## What went well\n\n- edited\n", None);
        let edited = readable(&app, 120, 24);
        assert!(
            edited.contains("notes updated, not written yet"),
            "{edited}"
        );
    }

    #[test]
    fn a_finished_draft_message_is_visible_when_scrolled_down() {
        let (mut app, sprint, _repo) = closed_app();
        press(&mut app, KeyCode::Char('s'));
        {
            let view = app.view.retro.as_mut().expect("retro");
            view.work.notes.went_well = (1..=20)
                .map(|number| format!("- note {number}"))
                .collect::<Vec<_>>()
                .join("\n");
            view.scroll.set(u16::MAX);
            view.show_action.set(true);
        }
        draft(&mut app, &sprint, Ok(sample_draft()));
        let view = app.view.retro.as_ref().expect("retro stays open");
        assert_eq!(view.scroll.get(), 0);
        let screen = readable(&app, 120, 24);
        assert!(
            screen.contains("draft added · edit it before you write the document"),
            "{screen}"
        );
    }
}
