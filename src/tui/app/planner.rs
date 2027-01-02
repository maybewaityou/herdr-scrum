//! The sprint planner chat and accepting its plan.

use std::sync::mpsc::TryRecvError;

use jiff::ZonedDateTime;

use super::drafts::{self, FormDraft};
use super::view::{ChatRole, PlannerPreview, PlannerView, SprintView};
use super::{App, PlannerResult, PlannerTurn};
use crate::service::planner::{PlannerError, check_plan_reuse, resolve_plan_points};
use crate::service::{
    PLAN_REQUEST, PlanTarget, accept_plan, assignable_machines, detect_workflow,
    guard_plan_machines, parse_plan, plan_warnings, planner_cwd, resolve_plan_dependencies,
    run_turn,
};
use crate::store::{ItemFilter, SprintFilter};
use crate::tui::ui::status_text;

impl App {
    /// Drain planner turns and fold each reply into the conversation. Returns whether
    /// there were any.
    pub fn poll_planner_results(&mut self) -> bool {
        let mut any = false;
        loop {
            let result = self.planner_rx.try_recv();
            any |= result.is_ok();
            match result {
                Ok(result) => {
                    // A cleared conversation starts a new session; late replies
                    // from the old one must not leak into it.
                    if result.session != self.view.planner.session {
                        continue;
                    }
                    self.view.planner.busy = false;
                    self.view.planner.scroll_back.set(0);
                    match result.turn {
                        PlannerTurn::Chat => match result.result {
                            Ok(text) => self.view.planner.say(ChatRole::Assistant, text),
                            Err(error) => self
                                .view
                                .planner
                                .note(ChatRole::Error, status_text!("planner error: {}", error)),
                        },
                        PlannerTurn::Plan => match result.result {
                            Ok(text) => {
                                let days = self.config.sprint_days();
                                match parse_plan(&text, days) {
                                    Ok(mut plan) => {
                                        let resolved = match resolve_plan_dependencies(
                                            &self.store,
                                            &self.board,
                                            &plan,
                                        )
                                        .and_then(|_| {
                                            check_plan_reuse(&self.store, &self.board, &plan)
                                        })
                                        .and_then(|_| {
                                            resolve_plan_points(&self.store, &self.board, &plan)
                                                .map_err(anyhow::Error::from)
                                        }) {
                                            Ok(points) => points,
                                            Err(error) => {
                                                self.view.planner.note(
                                                    ChatRole::Error,
                                                    status_text!(
                                                        "could not read the plan: {}. Refine the conversation and generate the plan again.",
                                                        format!("{error:#}")
                                                    ),
                                                );
                                                continue;
                                            }
                                        };
                                        plan.resolved_points = Some(resolved);
                                        let missing_document = result.requirements_expected
                                            && plan.requirements.is_none();
                                        let (items, points) =
                                            (plan.items.len(), plan.total_points());
                                        let ready = if plan.requirements.is_some() {
                                            status_text!(
                                                "sprint plan ready · {} items · {} points · requirements doc included · preview below",
                                                items,
                                                points
                                            )
                                        } else {
                                            status_text!(
                                                "sprint plan ready · {} items · {} points · preview below",
                                                items,
                                                points
                                            )
                                        };
                                        self.view.planner.note(ChatRole::Info, ready);
                                        if missing_document {
                                            self.view.planner.note(
                                                ChatRole::Info,
                                                status_text!(
                                                    "the planner did not include a requirements document; \
                                                     refine the conversation and generate the plan again to get one"
                                                ),
                                            );
                                        }
                                        let warnings = plan_warnings(
                                            &self.store,
                                            &self.board,
                                            &self.config,
                                            &plan,
                                        )
                                        .unwrap_or_default();
                                        self.view.planner_preview = Some(PlannerPreview {
                                            plan,
                                            warnings,
                                            scroll: Default::default(),
                                        });
                                        if !self.view.planner_open {
                                            let ready =
                                                status_text!("sprint plan ready · G to review");
                                            self.report(ready, false);
                                        }
                                    }
                                    Err(error) => self.view.planner.note(
                                        ChatRole::Error,
                                        status_text!(
                                            "could not read the plan: {}. Refine the conversation and generate the plan again.",
                                            error
                                        ),
                                    ),
                                }
                            }
                            Err(error) => self
                                .view
                                .planner
                                .note(ChatRole::Error, status_text!("planner error: {}", error)),
                        },
                    }
                }
                Err(TryRecvError::Empty | TryRecvError::Disconnected) => return any,
            }
        }
    }

    pub(super) fn open_planner(&mut self) {
        self.view.planner_open = true;
        self.view.planner.scroll_back.set(0);
        if self.view.planner.input.is_empty()
            && let Some(FormDraft::Planner { text }) = self.saved_draft(drafts::planner_key())
        {
            self.view.planner.input = text;
        }
        self.view
            .info(status_text!("sprint planner: describe requirements"));
    }

    /// The conversation is kept, but a message that was not sent is discarded, as in
    /// a form.
    pub(super) fn close_planner(&mut self) {
        self.view.planner_open = false;
        self.view.planner.input.clear();
        self.view.planner_preview = None;
        self.discard_draft(drafts::planner_key());
        self.view
            .info(status_text!("sprint planner closed · G to reopen"));
    }

    /// Start over with a brand-new session id, so the headless agent also
    /// forgets the old conversation.
    pub(super) fn clear_planner(&mut self) {
        self.view.planner = PlannerView::default();
        self.view.planner_preview = None;
        self.discard_draft(drafts::planner_key());
        self.view.planner.note(
            ChatRole::Info,
            status_text!("conversation cleared · new session"),
        );
    }

    pub(super) fn submit_planner_message(&mut self) {
        if self.view.planner.busy {
            return;
        }
        let text = self.view.planner.input.trim().to_string();
        if text.is_empty() {
            return;
        }
        self.view.planner.input.clear();
        self.discard_draft(drafts::planner_key());
        self.view.planner.say(ChatRole::User, text.clone());
        self.view.planner.busy = true;
        self.spawn_planner_turn(text, PlannerTurn::Chat);
    }

    pub(super) fn generate_planner_plan(&mut self) {
        if self.view.planner.busy {
            return;
        }
        if !self
            .view
            .planner
            .messages
            .iter()
            .any(|message| message.role == ChatRole::User)
        {
            self.view.planner.note(
                ChatRole::Error,
                status_text!("describe your requirements before generating a plan"),
            );
            return;
        }
        if let Ok(Some(active)) = self.store.current_sprint(self.board.id) {
            self.view.planner.note(
                ChatRole::Error,
                status_text!(
                    "{} is active; close it from the board (X) before starting a new sprint",
                    active.name
                ),
            );
            return;
        }

        self.view
            .planner
            .note(ChatRole::Info, status_text!("drafting the sprint plan…"));
        self.view.planner.busy = true;
        self.spawn_planner_turn(PLAN_REQUEST.to_string(), PlannerTurn::Plan);
    }

    fn spawn_planner_turn(&mut self, message: String, turn: PlannerTurn) {
        let config = self.config.clone();
        let planner = config.sprint_planner.clone();
        let session = self.view.planner.session.clone();
        let board = self.board.clone();
        let today = ZonedDateTime::now().date();
        let cwd = planner_cwd(&self.board);

        // The planner sees the unsprinted product backlog so it can reuse
        // existing keys instead of duplicating work.
        let backlog = self
            .store
            .list_items(
                self.board.id,
                ItemFilter {
                    status: None,
                    sprint: SprintFilter::Backlog,
                    include_archived: false,
                },
            )
            .unwrap_or_default();

        let product_goal = self.view.product_goal.clone();
        let forecast = crate::service::flow::velocity_forecast(
            &self.view.sprints,
            config.sprint.forecast_sprints(),
        );
        let machines = assignable_machines(&self.store, &self.board, &config);
        let machines = machines.unwrap_or_default();
        let result_session = session.clone();
        let tx = self.planner_tx.clone();
        std::thread::spawn(move || {
            // Detection walks the skill directories, so keep it off the UI
            // thread along with the rest of the planner turn.
            let workflow = detect_workflow(planner.skills);
            let system = crate::service::planner::system_prompt_with_context(
                &board,
                today,
                workflow.as_ref(),
                &backlog,
                product_goal.as_deref(),
                forecast.as_ref(),
                &machines,
            );
            let result = run_turn(&planner, &session, &system, &cwd, &message)
                .map_err(|error| format!("{error}"));
            let _ = tx.send(PlannerResult {
                session: result_session,
                turn,
                result,
                requirements_expected: workflow.is_some(),
            });
        });
    }

    /// Keep a message that was typed but not sent when accepting a plan closes the planner,
    /// so that it is still there when the planner opens again or the board restarts.
    fn keep_planner_draft(&self) {
        if self.is_joined() {
            return;
        }
        let key = drafts::planner_key();
        if self.view.planner.input.is_empty() {
            self.discard_draft(key);
            return;
        }
        let draft = FormDraft::Planner {
            text: self.view.planner.input.clone(),
        };
        if let Ok(value) = serde_json::to_value(draft) {
            let _ = crate::service::save_form_draft(
                &crate::config::unsaved_dir(),
                &self.board,
                key,
                value,
            );
        }
    }

    pub(super) fn accept_planner_plan(&mut self) {
        let Some(preview) = self.view.planner_preview.clone() else {
            return;
        };
        if let Ok(Some(active)) = self.store.current_sprint(self.board.id) {
            self.view.planner_preview = None;
            self.view.planner.note(
                ChatRole::Error,
                status_text!(
                    "{} is active; close it from the board (X), then generate the plan again",
                    active.name
                ),
            );
            return;
        }

        let plan = &preview.plan;
        if let Err(error) = guard_plan_machines(&self.store, &self.board, &self.config, plan) {
            let reason = self.explain(&error);
            self.view.planner_preview = None;
            self.view.planner.note(
                ChatRole::Error,
                status_text!("could not create the sprint: {}", reason),
            );
            return;
        }

        let name = format!("sprint-{}", ZonedDateTime::now().strftime("%Y-%m-%d"));

        // A requirements document is persisted before touching SQLite. If the
        // write fails the preview stays open, so the user can fix the path and
        // retry instead of ending up with a sprint and no document.
        let document_root = if plan.requirements.is_some() {
            let repo_root = self.board.repo_root.clone();
            let Some(repo_root) = repo_root.filter(|path| std::path::Path::new(path).is_dir())
            else {
                self.view.planner.note(
                    ChatRole::Error,
                    status_text!(
                        "this board has no repository root, so the requirements document cannot be saved"
                    ),
                );
                return;
            };
            Some(std::path::PathBuf::from(repo_root))
        } else {
            None
        };

        let warnings =
            plan_warnings(&self.store, &self.board, &self.config, plan).unwrap_or_default();
        match accept_plan(
            &mut self.store,
            &self.board,
            plan,
            PlanTarget::New,
            &name,
            document_root.as_deref(),
        ) {
            Ok(accepted) => {
                self.view.planner_preview = None;
                self.view.planner_open = false;
                self.keep_planner_draft();
                self.view.show_sprint_view(SprintView::CurrentWork);
                self.pending_select = accepted
                    .created
                    .first()
                    .or_else(|| accepted.reused.first())
                    .map(|item| item.key.clone());
                let (name, new) = (&accepted.sprint.name, accepted.created.len());
                let mut message = if accepted.reused.is_empty() {
                    status_text!("started {} with {} new item(s)", name, new)
                } else {
                    let reused = accepted.reused.len();
                    status_text!(
                        "started {} with {} new item(s) and {} reused",
                        name,
                        new,
                        reused
                    )
                };
                if let Some(document) = accepted.requirements_path {
                    message.push(status_text!("requirements: {}", document));
                }
                for warning in &warnings {
                    message.push(self.message(warning));
                }
                self.view.info(message);
                self.reload_requested = true;
            }
            Err(error) => {
                if matches!(
                    error.downcast_ref::<PlannerError>(),
                    Some(PlannerError::SaveDoc { .. })
                ) {
                    let reason = format!("{error:#}");
                    self.view.planner.note(
                        ChatRole::Error,
                        status_text!("could not save the requirements document: {}", reason),
                    );
                } else {
                    let reason = self.explain(&error);
                    self.view.planner_preview = None;
                    self.view.planner.note(
                        ChatRole::Error,
                        status_text!("could not create the sprint: {}", reason),
                    );
                }
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use crossterm::event::{KeyCode, KeyModifiers};
    use jiff::ZonedDateTime;

    use crate::domain::{Difficulty, ItemKind, Status};
    use crate::store::{ItemFilter, SprintFilter, Store, connect_to_sample_hub};
    use crate::tui::app::test_support::*;
    use crate::tui::app::view::{ChatRole, PlannerPreview, new_planner_session};
    use crate::tui::app::{App, Modal, PlannerResult, PlannerTurn, TextTarget};
    use crate::tui::ui;

    #[test]
    fn g_opens_the_planner_with_a_greeting() {
        let mut app = test_app();

        app.handle_key(KeyCode::Char('G'), KeyModifiers::NONE);

        assert!(app.view.planner_open);
        assert_eq!(app.view.planner.messages.len(), 1);
        assert_eq!(app.view.planner.messages[0].role, ChatRole::Assistant);
        assert!(!app.view.planner.session.is_empty());
    }

    #[test]
    fn planner_sessions_are_lowercase_uuid_v4() {
        let first = new_planner_session();
        let second = new_planner_session();

        assert_ne!(first, second);
        assert_eq!(first.len(), 36);
        assert_eq!(first.matches('-').count(), 4);
        assert_eq!(&first[14..15], "4");
        assert!(matches!(&first[19..20], "8" | "9" | "a" | "b"));
        assert!(first.chars().all(|ch| ch.is_ascii_hexdigit() || ch == '-'));
        assert!(!first.chars().any(|ch| ch.is_ascii_uppercase()));
    }

    #[test]
    fn clearing_the_conversation_starts_a_new_session() {
        let mut app = test_app();
        app.view.planner_open = true;
        app.view.planner.input = "draft".to_string();
        app.view.planner.say(ChatRole::User, "hello");
        let old_session = app.view.planner.session.clone();

        app.handle_key(KeyCode::Char('l'), KeyModifiers::CONTROL);

        assert_ne!(app.view.planner.session, old_session);
        assert!(app.view.planner.input.is_empty());
        assert_eq!(app.view.planner.messages[0].role, ChatRole::Assistant);
        assert!(
            app.view
                .planner
                .messages
                .iter()
                .any(|message| message.text.contains("cleared"))
        );
    }

    #[test]
    fn closing_the_planner_discards_only_the_message_that_was_not_sent() {
        let mut app = test_app();
        app.handle_key(KeyCode::Char('G'), KeyModifiers::NONE);
        app.view.planner.say(ChatRole::User, "hello");
        app.view.planner.busy = true;
        app.handle_key(KeyCode::Char('x'), KeyModifiers::NONE);

        app.handle_key(KeyCode::Esc, KeyModifiers::NONE);
        assert!(app.view.planner_open);
        assert_eq!(app.view.planner.input, "x");
        // The plan arrives and covers the question. Its Esc is about the plan.
        let session = app.view.planner.session.clone();
        app.planner_tx
            .send(PlannerResult {
                session,
                turn: PlannerTurn::Plan,
                result: Ok(r#"{"days":7,"items":[{"title":"Do it"}]}"#.to_string()),
                requirements_expected: false,
            })
            .unwrap();
        app.poll_planner_results();
        app.handle_key(KeyCode::Esc, KeyModifiers::NONE);
        assert!(app.view.planner_preview.is_none());
        app.handle_key(KeyCode::Esc, KeyModifiers::NONE);
        assert_eq!(app.view.planner.input, "x");

        app.handle_key(KeyCode::Esc, KeyModifiers::NONE);
        assert!(!app.view.planner_open);
        app.handle_key(KeyCode::Char('G'), KeyModifiers::NONE);
        assert!(app.view.planner.input.is_empty());
        let messages = &app.view.planner.messages;
        assert!(messages.iter().any(|message| message.text == "hello"));
        // Nothing is left to ask about.
        app.handle_key(KeyCode::Esc, KeyModifiers::NONE);
        assert!(!app.view.planner_open);
    }

    /// The human finishes what they are writing first, and it is still there after the plan.
    #[test]
    fn a_plan_waits_below_the_text_box() {
        let mut app = test_app();
        let press = |app: &mut App, code| app.handle_key(code, KeyModifiers::NONE);
        press(&mut app, KeyCode::Char('G'));
        app.view.planner.say(ChatRole::User, "hello");
        app.view.planner.busy = true;
        app.open_text_box(TextTarget::Planner);
        press(&mut app, KeyCode::Char('a'));
        let session = app.view.planner.session.clone();
        app.planner_tx
            .send(PlannerResult {
                session,
                turn: PlannerTurn::Plan,
                result: Ok(r#"{"days":7,"items":[{"title":"Do it"}]}"#.to_string()),
                requirements_expected: false,
            })
            .unwrap();
        app.poll_planner_results();
        assert_eq!(app.view.active_modal(), Some(Modal::TextBox));
        press(&mut app, KeyCode::Char('y'));
        app.handle_key(KeyCode::Char('s'), KeyModifiers::CONTROL);
        assert_eq!(app.view.active_modal(), Some(Modal::PlannerPreview));
        press(&mut app, KeyCode::Esc);
        assert_eq!(app.view.active_modal(), Some(Modal::Planner));
        assert_eq!(app.view.planner.input, "ay");
    }

    #[test]
    fn chat_replies_are_appended_and_clear_busy() {
        let mut app = test_app();
        app.view.planner_open = true;
        app.view.planner.busy = true;
        let session = app.view.planner.session.clone();
        app.planner_tx
            .send(PlannerResult {
                session,
                turn: PlannerTurn::Chat,
                result: Ok("What is the goal?".to_string()),
                requirements_expected: false,
            })
            .unwrap();

        app.poll_planner_results();

        assert!(!app.view.planner.busy);
        assert_eq!(
            app.view
                .planner
                .messages
                .last()
                .map(|message| message.text.as_str()),
            Some("What is the goal?")
        );
    }

    #[test]
    fn replies_from_a_cleared_session_are_ignored() {
        let mut app = test_app();
        app.view.planner_open = true;
        app.view.planner.busy = true;
        let old_session = app.view.planner.session.clone();
        app.clear_planner();
        app.planner_tx
            .send(PlannerResult {
                session: old_session,
                turn: PlannerTurn::Chat,
                result: Ok("stale reply".to_string()),
                requirements_expected: false,
            })
            .unwrap();

        app.poll_planner_results();

        assert!(
            app.view
                .planner
                .messages
                .iter()
                .all(|message| message.text != "stale reply")
        );
    }

    #[test]
    fn plan_replies_open_a_preview() {
        let mut app = test_app();
        app.view.planner_open = true;
        app.view.planner.busy = true;
        let session = app.view.planner.session.clone();
        app.planner_tx
            .send(PlannerResult {
                session,
                turn: PlannerTurn::Plan,
                result: Ok(
                    r#"{"goal":"ship it","days":7,"items":[{"title":"Do it"}]}"#.to_string(),
                ),
                requirements_expected: false,
            })
            .unwrap();

        app.poll_planner_results();

        let preview = app.view.planner_preview.as_ref().expect("preview");
        assert_eq!(preview.plan.goal.as_deref(), Some("ship it"));
        assert_eq!(preview.plan.days, 7);
        assert_eq!(preview.plan.items.len(), 1);
    }

    #[test]
    fn a_missing_requirements_document_is_surfaced() {
        let mut app = test_app();
        app.view.planner_open = true;
        app.view.planner.busy = true;
        let session = app.view.planner.session.clone();
        app.planner_tx
            .send(PlannerResult {
                session,
                turn: PlannerTurn::Plan,
                result: Ok(
                    r#"{"goal":"ship it","days":7,"items":[{"title":"Do it"}]}"#.to_string(),
                ),
                requirements_expected: true,
            })
            .unwrap();

        app.poll_planner_results();

        assert!(app.view.planner_preview.is_some());
        assert!(app.view.planner.messages.iter().any(|message| {
            message
                .text
                .contains("did not include a requirements document")
        }));
    }

    /// The board on a real database, so that a trigger can be put on it.
    fn app_on_disk(dir: &tempfile::TempDir) -> (App, std::path::PathBuf) {
        let path = dir.path().join("scrum.db");
        let mut app = test_app();
        app.store = Store::open(&path).expect("store");
        app.board = app
            .store
            .get_or_create_board("demo", "Demo", None)
            .expect("board");
        (app, path)
    }

    fn add_trigger(path: &std::path::Path, sql: &str) {
        rusqlite::Connection::open(path)
            .expect("database")
            .execute_batch(sql)
            .expect("trigger");
    }

    fn preview_plan(app: &mut App, text: &str) {
        let plan = crate::service::parse_plan(text, 14).expect("plan");
        app.view.planner_open = true;
        app.view.planner_preview = Some(PlannerPreview {
            plan,
            warnings: Vec::new(),
            scroll: Default::default(),
        });
    }

    fn items_of(app: &App) -> Vec<crate::domain::Item> {
        app.store
            .list_items(
                app.board.id,
                ItemFilter {
                    status: None,
                    sprint: SprintFilter::All,
                    include_archived: false,
                },
            )
            .expect("items")
    }

    #[test]
    fn a_plan_whose_goal_item_cannot_be_marked_leaves_nothing_behind() {
        let run = || -> (String, bool, usize, bool) {
            let dir = tempfile::tempdir().expect("dir");
            let (mut app, path) = app_on_disk(&dir);
            app.store
                .create_item(app.board.id, &sample_new_item("reuse me"), None)
                .expect("item");
            add_trigger(
                &path,
                "CREATE TRIGGER refuse_goal BEFORE UPDATE OF goal_item ON item
                 BEGIN SELECT RAISE(ABORT, 'goal refused'); END",
            );
            preview_plan(
                &mut app,
                r#"{"goal":"ship it","days":7,"items":[
                    {"title":"fresh"},
                    {"title":"reuse me","existing_key":"S-1","goal_item":true}
                ]}"#,
            );

            app.accept_planner_plan();

            let items = items_of(&app);
            let message = app.view.planner.messages.last().expect("a message");
            assert_eq!(message.role, ChatRole::Error);
            (
                message.text.clone(),
                app.store
                    .current_sprint(app.board.id)
                    .expect("sprint")
                    .is_some(),
                items.len(),
                items.iter().any(|item| item.goal_item),
            )
        };

        let (english, sprint, items, goal) = run();
        assert!(!sprint, "no sprint can stay");
        assert_eq!(items, 1, "only the backlog item stays");
        assert!(!goal, "its goal mark is rolled back");
        assert!(
            english.contains("could not create the sprint:") && english.contains("goal refused"),
            "{english}"
        );
        let chinese = ui::in_chinese(run).0;
        assert!(chinese.contains("无法创建冲刺："), "{chinese}");
    }

    #[test]
    fn a_plan_whose_requirements_document_cannot_be_linked_leaves_nothing_behind() {
        let run = || -> (String, bool, usize, bool) {
            let repo = tempfile::tempdir().expect("repo");
            let dir = tempfile::tempdir().expect("dir");
            let (mut app, path) = app_on_disk(&dir);
            app.board.repo_root = Some(repo.path().display().to_string());
            add_trigger(
                &path,
                "CREATE TRIGGER refuse_link BEFORE UPDATE OF requirements_path ON sprint
                 BEGIN SELECT RAISE(ABORT, 'link refused'); END",
            );
            preview_plan(
                &mut app,
                r##"{"goal":"ship it","days":7,"requirements":"# Spec","items":[{"title":"fresh"}]}"##,
            );

            app.accept_planner_plan();

            let items = items_of(&app);
            let message = app.view.planner.messages.last().expect("a message");
            assert_eq!(message.role, ChatRole::Error);
            let name = format!("sprint-{}.md", ZonedDateTime::now().strftime("%Y-%m-%d"));
            let document_left = repo.path().join("docs/requirements").join(name).exists();
            (
                message.text.clone(),
                app.store
                    .current_sprint(app.board.id)
                    .expect("sprint")
                    .is_some(),
                items.len(),
                document_left,
            )
        };

        let (english, sprint, items, document_left) = run();
        assert!(!sprint, "no sprint can stay");
        assert_eq!(items, 0, "no new item can stay");
        assert!(!document_left, "the document is removed again");
        assert!(
            english.contains("could not create the sprint:") && english.contains("link refused"),
            "{english}"
        );
        let chinese = ui::in_chinese(run).0;
        assert!(chinese.contains("无法创建冲刺："), "{chinese}");
    }

    #[test]
    fn accepting_a_plan_starts_a_sprint_and_creates_items() {
        let mut app = test_app();
        let plan = crate::service::parse_plan(
            r#"{"goal":"ship it","days":7,"items":[{"title":"Do it","kind":"bug","priority":1,"points":2}]}"#,
            14,
        )
        .expect("plan");
        app.view.planner_open = true;
        app.view.planner_preview = Some(PlannerPreview {
            plan,
            warnings: Vec::new(),
            scroll: Default::default(),
        });

        app.accept_planner_plan();

        let sprint = app.store.current_sprint(app.board.id).unwrap().unwrap();
        assert_eq!(sprint.goal.as_deref(), Some("ship it"));
        let items = app
            .store
            .list_items_for_sprint(app.board.id, sprint.id, false)
            .unwrap();
        assert_eq!(items.len(), 1);
        assert_eq!(items[0].title, "Do it");
        assert_eq!(items[0].kind, ItemKind::Bug);
        assert_eq!(items[0].status, Status::Backlog);
        assert!(!app.view.planner_open);
        assert!(app.view.planner_preview.is_none());
        assert_eq!(app.pending_select.as_deref(), Some(items[0].key.as_str()));
        assert!(app.reload_requested);
    }

    #[test]
    fn accepting_a_plan_writes_the_requirements_document() {
        let repo = tempfile::tempdir().unwrap();
        let mut app = test_app();
        app.board.repo_root = Some(repo.path().display().to_string());
        let plan = crate::service::parse_plan(
            r##"{"goal":"ship it","days":7,"requirements":"# Spec\n\nBody","items":[{"title":"Do it"}]}"##,
            14,
        )
        .expect("plan");
        app.view.planner_open = true;
        app.view.planner_preview = Some(PlannerPreview {
            plan,
            warnings: Vec::new(),
            scroll: Default::default(),
        });

        app.accept_planner_plan();

        let name = format!("sprint-{}.md", ZonedDateTime::now().strftime("%Y-%m-%d"));
        let doc = repo.path().join("docs/requirements").join(name);
        assert_eq!(std::fs::read_to_string(doc).unwrap(), "# Spec\n\nBody\n");
        assert!(app.view.status.contains("requirements: docs/requirements/"));
        assert!(app.store.current_sprint(app.board.id).unwrap().is_some());
    }

    #[test]
    fn a_plan_for_an_unknown_or_excluded_machine_leaves_nothing_behind() {
        let repo = tempfile::tempdir().unwrap();
        let mut app = test_app();
        app.board.repo_root = Some(repo.path().display().to_string());
        connect_to_sample_hub(&mut app.store);
        let plan = |machine: &str| {
            let text = format!(
                r##"{{"goal":"ship it","days":7,"requirements":"# Spec","items":[
                    {{"title":"Do it","machine":"{machine}"}}]}}"##
            );
            let plan = crate::service::parse_plan(&text, 14).expect("plan");
            Some(PlannerPreview {
                plan,
                warnings: Vec::new(),
                scroll: Default::default(),
            })
        };
        app.view.planner_open = true;
        app.view.planner_preview = plan("new");
        app.accept_planner_plan();

        assert!(!repo.path().join("docs").exists());
        assert!(app.store.current_sprint(app.board.id).unwrap().is_none());
        assert!(app.view.planner_preview.is_none() && app.view.planner_open);
        let message = app.view.planner.messages.last().expect("a message");
        assert_eq!(message.role, ChatRole::Error);
        assert_eq!(
            message.text,
            "could not create the sprint: no machine named new is registered with the hub; \
             there are: air, mini, studio, vps"
        );

        app.config = toml::from_str("[machines.vps]\nassign = false\n").unwrap();
        app.view.planner_preview = plan("vps");
        app.accept_planner_plan();
        assert!(!repo.path().join("docs").exists());
        assert!(app.store.current_sprint(app.board.id).unwrap().is_none());
        assert_eq!(
            app.view.planner.messages.last().expect("a message").text,
            "could not create the sprint: vps gets no new items: \
             `[machines.vps] assign = false` in config.toml"
        );

        let settings = "[machines.vps]\nmax_difficulty = \"easy\"\n";
        app.config = toml::from_str(settings).unwrap();
        app.view.planner_preview = plan("vps");
        app.accept_planner_plan();
        assert!(app.store.current_sprint(app.board.id).unwrap().is_none());
        assert_eq!(
            app.view.planner.messages.last().expect("a message").text,
            "could not create the sprint: \"Do it\" is medium by default, and vps only takes items \
             up to easy: `[machines.vps] max_difficulty = \"easy\"` in config.toml; change the \
             difficulty of the item or this setting, or choose another machine"
        );

        app.view.planner_preview = plan("air");
        app.accept_planner_plan();
        assert!(app.store.current_sprint(app.board.id).unwrap().is_some());
    }

    #[test]
    fn a_plan_without_a_document_does_not_touch_docs() {
        let repo = tempfile::tempdir().unwrap();
        let mut app = test_app();
        app.board.repo_root = Some(repo.path().display().to_string());
        let plan = crate::service::parse_plan(
            r#"{"goal":"ship it","days":7,"items":[{"title":"Do it"}]}"#,
            14,
        )
        .expect("plan");
        app.view.planner_open = true;
        app.view.planner_preview = Some(PlannerPreview {
            plan,
            warnings: Vec::new(),
            scroll: Default::default(),
        });

        app.accept_planner_plan();

        assert!(!repo.path().join("docs").exists());
        assert!(app.store.current_sprint(app.board.id).unwrap().is_some());
    }

    #[test]
    fn generating_before_describing_requirements_is_rejected() {
        let mut app = test_app();

        app.generate_planner_plan();

        assert!(!app.view.planner.busy);
        assert_eq!(
            app.view.planner.messages.last().map(|message| message.role),
            Some(ChatRole::Error)
        );
    }

    #[test]
    fn generating_while_a_sprint_is_active_is_rejected() {
        let mut app = test_app();
        app.store
            .start_sprint(app.board.id, "current", 7, None)
            .unwrap();
        app.view.planner.say(ChatRole::User, "plan the next one");

        app.generate_planner_plan();

        assert!(!app.view.planner.busy);
        assert!(
            app.view
                .planner
                .messages
                .last()
                .is_some_and(|message| message.text.contains("is active"))
        );
    }

    /// S-1 is assigned to `air`, which takes items up to medium.
    fn planner_with_limited_air() -> App {
        let mut app = test_app();
        let mut new = sample_new_item("first");
        new.machine = Some("air".to_string());
        app.store
            .create_item(app.board.id, &new, None)
            .expect("item");
        load_all_items(&mut app);
        app.config =
            toml::from_str("[machines.air]\nmax_difficulty = \"medium\"\n").expect("config");
        app
    }

    fn reply_with_plan(app: &mut App, plan: &str) {
        app.view.planner_open = true;
        app.view.planner.busy = true;
        let session = app.view.planner.session.clone();
        app.planner_tx
            .send(PlannerResult {
                session,
                turn: PlannerTurn::Plan,
                result: Ok(plan.to_string()),
                requirements_expected: false,
            })
            .unwrap();
        app.poll_planner_results();
    }

    const TOO_HARD: &str = "S-1 is hard now, and air only takes items up to medium: \
        `[machines.air] max_difficulty = \"medium\"` in config.toml; it cannot be started there \
        unless you change its difficulty or this setting, or assign it to another machine";

    #[test]
    fn the_planner_preview_warns_when_a_reused_item_becomes_too_hard() {
        let mut app = planner_with_limited_air();
        reply_with_plan(
            &mut app,
            r#"{"items":[{"title":"first","existing_key":"S-1","difficulty":"hard"}]}"#,
        );

        let preview = app.view.planner_preview.as_ref().expect("preview");
        assert_eq!(preview.warnings.len(), 1);
        assert_eq!(preview.warnings[0].to_string(), TOO_HARD);
        let english = shown(&app);
        assert!(english.contains("S-1 is hard now"), "{english}");
        let chinese = ui::in_chinese(|| shown(&app));
        let chinese = chinese.replace(' ', "");
        assert!(chinese.contains("S-1的难度现在是困难"), "{chinese}");
    }

    #[test]
    fn accepting_a_plan_that_makes_a_reused_item_too_hard_saves_it_and_warns() {
        let plan = r#"{"items":[{"title":"first","existing_key":"S-1","difficulty":"hard"}]}"#;
        let run = || {
            let mut app = planner_with_limited_air();
            reply_with_plan(&mut app, plan);
            app.accept_planner_plan();
            let item = app
                .store
                .get_item(app.board.id, "S-1")
                .expect("get")
                .expect("item");
            (
                item.difficulty,
                app.view.status.to_string(),
                app.store.current_sprint(app.board.id).expect("sprint"),
            )
        };

        let (difficulty, english, sprint) = run();
        assert_eq!(difficulty, Some(Difficulty::Hard));
        assert!(sprint.is_some());
        assert!(english.contains(TOO_HARD), "{english}");
        let (difficulty, chinese, _) = ui::in_chinese(run);
        assert_eq!(difficulty, Some(Difficulty::Hard));
        let chinese = chinese.replace(' ', "");
        assert!(chinese.contains("S-1的难度现在是困难"), "{chinese}");
    }

    #[test]
    fn a_newer_message_is_not_replaced_by_a_stale_draft_after_accepting_a_plan() {
        use crate::service::{load_form_draft, remove_form_draft, save_form_draft};
        use crate::tui::app::drafts::{self, FormDraft};

        let slug = format!("s351-planner-draft-{}", std::process::id());
        let mut store = Store::open_in_memory().expect("store");
        let board = store
            .get_or_create_board(&slug, "Demo", None)
            .expect("board");
        let mut app = App::for_board(store, board, crate::config::Config::default());
        let root = crate::config::unsaved_dir();
        let key = drafts::planner_key();
        let _ = remove_form_draft(&root, &app.board, key);
        let old = FormDraft::Planner {
            text: "old draft".to_string(),
        };
        save_form_draft(&root, &app.board, key, serde_json::to_value(old).unwrap()).unwrap();

        app.open_planner();
        assert_eq!(app.view.planner.input, "old draft");
        app.view.planner.input = "old draft and more".to_string();
        let plan =
            crate::service::parse_plan(r#"{"items":[{"title":"Do it"}]}"#, 14).expect("plan");
        app.view.planner_preview = Some(PlannerPreview {
            plan,
            warnings: Vec::new(),
            scroll: Default::default(),
        });
        app.accept_planner_plan();
        assert!(!app.view.planner_open);

        app.open_planner();
        assert_eq!(app.view.planner.input, "old draft and more");
        let saved = load_form_draft(&root, &app.board, key).expect("the newer draft");
        let saved: FormDraft = serde_json::from_value(saved).unwrap();
        assert_eq!(
            saved,
            FormDraft::Planner {
                text: "old draft and more".to_string()
            }
        );
        let _ = remove_form_draft(&root, &app.board, key);
    }

    #[test]
    fn a_plan_reusing_a_missing_or_finished_item_is_refused_before_the_preview() {
        let mut app = test_app();
        app.store
            .create_item(app.board.id, &sample_new_item("finished"), None)
            .expect("item");
        for status in [
            Status::Ready,
            Status::InProgress,
            Status::Review,
            Status::Done,
        ] {
            app.store.move_item(app.board.id, "S-1", status).unwrap();
        }
        for key in ["S-99", "S-1"] {
            let plan = format!(r#"{{"items":[{{"title":"again","existing_key":"{key}"}}]}}"#);
            reply_with_plan(&mut app, &plan);
            assert!(app.view.planner_preview.is_none(), "{key}");
            let last = app.view.planner.messages.last().expect("a message");
            assert_eq!(last.role, ChatRole::Error, "{key}: {last:?}");
            assert!(
                last.text.contains("could not read the plan") && last.text.contains(key),
                "{key}: {}",
                last.text
            );
        }
    }

    #[test]
    fn the_planner_preview_shows_the_points_a_reused_item_will_keep() {
        let mut app = test_app();
        let mut item = sample_new_item("first");
        item.points = Some(5);
        app.store
            .create_item(app.board.id, &item, None)
            .expect("item");
        reply_with_plan(
            &mut app,
            r#"{"items":[{"title":"first","existing_key":"S-1","points":2}]}"#,
        );

        let preview = app.view.planner_preview.as_ref().expect("preview");
        assert_eq!(preview.plan.total_points(), 5);
        let warning =
            "S-1 already has 5 points on the board; the 2 points in the plan do not take effect";
        assert_eq!(
            preview
                .warnings
                .iter()
                .map(ToString::to_string)
                .collect::<Vec<_>>(),
            vec![warning.to_string()]
        );
        let english = shown(&app);
        assert!(english.contains("1 items  ·  5 points"), "{english}");
        assert!(english.contains("5pt"), "{english}");
        assert!(english.contains(warning), "{english}");
        let chinese = ui::in_chinese(|| shown(&app));
        let chinese = chinese.replace(' ', "");
        assert!(chinese.contains("1项·5点"), "{chinese}");
        assert!(chinese.contains("5点"), "{chinese}");
        assert!(
            chinese.contains("S-1在看板上已有5点；计划里的2点不会生效"),
            "{chinese}"
        );

        app.accept_planner_plan();
        let item = app
            .store
            .get_item(app.board.id, "S-1")
            .expect("get")
            .expect("item");
        assert_eq!(item.points, Some(5));
    }

    #[test]
    fn the_planner_preview_shows_the_board_points_when_the_plan_writes_none() {
        let mut app = test_app();
        let mut item = sample_new_item("first");
        item.points = Some(5);
        app.store
            .create_item(app.board.id, &item, None)
            .expect("item");
        reply_with_plan(
            &mut app,
            r#"{"items":[{"title":"first","existing_key":"S-1"}]}"#,
        );

        let preview = app.view.planner_preview.as_ref().expect("preview");
        assert_eq!(preview.plan.total_points(), 5);
        assert!(preview.warnings.is_empty(), "{:?}", preview.warnings);
        let english = shown(&app);
        assert!(english.contains("1 items  ·  5 points"), "{english}");
        assert!(english.contains("5pt"), "{english}");
        assert!(!english.contains("0 points"), "{english}");
        assert!(!english.contains(" - "), "{english}");
    }

    #[test]
    fn the_planner_preview_warns_nothing_when_the_difficulty_is_not_too_hard() {
        let mut app = planner_with_limited_air();
        for plan in [
            // Changed, but within the limit.
            r#"{"items":[{"title":"first","existing_key":"S-1","difficulty":"medium"}]}"#,
            // Unchanged: no difficulty, or the one that it counts as.
            r#"{"items":[{"title":"first","existing_key":"S-1"}]}"#,
            r#"{"items":[{"title":"first","existing_key":"S-1","difficulty":"none"}]}"#,
        ] {
            reply_with_plan(&mut app, plan);
            let preview = app.view.planner_preview.as_ref().expect("preview");
            assert!(
                preview.warnings.is_empty(),
                "{plan}: {:?}",
                preview.warnings
            );
        }
    }
}
