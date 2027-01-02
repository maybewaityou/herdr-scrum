//! What the human has typed into a built-in form, kept until the form is submitted or
//! discarded, also if the board ends before that. The next time the form opens, it goes on
//! from there. The notes of a Retrospective are kept in the same way until a document has them.

use std::path::Path;

use serde::{Deserialize, Serialize};

use super::App;
use super::forms::{
    LinkField, NewItemForm, NoteAction, SprintEditField, SprintField, SprintMode, TextTarget,
};
use super::view::{BoardView, Modal, RetroWork};
use crate::config::unsaved_dir;
use crate::service::retro::{RetroDraft, RetroNotes};
use crate::service::{Texts, load_form_draft, remove_form_draft, save_form_draft};

/// A form that was being filled in when the board ended.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(tag = "form", rename_all = "snake_case")]
pub(super) enum FormDraft {
    NewItem(NewItemForm),
    Rename {
        text: String,
    },
    Link {
        item_key: String,
        workspace: String,
        tab: String,
        pane: String,
        agent: String,
        field: LinkField,
    },
    Rework {
        item_key: String,
        text: String,
    },
    Prompt {
        item_key: String,
        text: String,
    },
    Note {
        item_key: String,
        action: NoteAction,
        text: String,
    },
    Sprint {
        days: String,
        goal: String,
        mode: SprintMode,
        field: SprintField,
    },
    SprintEdit {
        sprint_id: i64,
        name: String,
        days: String,
        goal: String,
        field: SprintEditField,
    },
    Planner {
        text: String,
    },
    SprintReview {
        sprint_id: i64,
        text: String,
    },
    /// The notes of a Retrospective that are in no document yet.
    Retro {
        text: String,
        unedited_draft: bool,
    },
}

/// What the planner has sent for the Retrospective of this sprint, while it is not among the notes.
type LateDraft<'a> = Option<(i64, &'a RetroDraft)>;

impl FormDraft {
    /// The notes of this sprint, with the draft that is `late`. They go on from this only if the
    /// board ends before they get it, so it is never in them twice.
    fn of_retro(sprint_id: i64, mut work: RetroWork, late: LateDraft<'_>) -> Option<Self> {
        if let Some((_, draft)) = late.filter(|(id, _)| *id == sprint_id) {
            work.add_draft(draft);
        }
        work.is_unwritten().then(|| Self::Retro {
            text: work.notes.sections(),
            unedited_draft: work.unedited_draft,
        })
    }

    /// Where the Retrospective goes on from this.
    pub(super) fn into_retro_work(self) -> Option<RetroWork> {
        let Self::Retro {
            text,
            unedited_draft,
        } = self
        else {
            return None;
        };
        Some(RetroWork {
            notes: RetroNotes::parse(&text),
            changed: true,
            unedited_draft,
            drafting: false,
        })
    }
}

pub(super) fn new_item_key() -> &'static str {
    "new-item"
}

pub(super) fn rename_key() -> &'static str {
    "rename"
}

pub(super) fn link_key(item_key: &str) -> String {
    format!("link-{item_key}")
}

pub(super) fn rework_key(item_key: &str) -> String {
    format!("rework-{item_key}")
}

pub(super) fn prompt_key(item_key: &str) -> String {
    format!("prompt-{item_key}")
}

pub(super) fn note_key(item_key: &str, action: NoteAction) -> String {
    let action = match action {
        NoteAction::Block => "block",
        NoteAction::Unblock => "unblock",
    };
    format!("note-{item_key}-{action}")
}

pub(super) fn sprint_key() -> &'static str {
    "sprint-start"
}

pub(super) fn sprint_edit_key(sprint_id: i64) -> String {
    format!("sprint-edit-{sprint_id}")
}

pub(super) fn planner_key() -> &'static str {
    "planner"
}

pub(super) fn sprint_review_key(sprint_id: i64) -> String {
    format!("sprint-review-{sprint_id}")
}

pub(super) fn retro_key(sprint_id: i64) -> String {
    format!("retro-{sprint_id}")
}

impl BoardView {
    /// Every open built-in form that keeps a draft, topmost first: the key of
    /// its draft, and the draft if the form has something that was not submitted.
    fn open_form_drafts(&self, late: LateDraft<'_>) -> Vec<(String, Option<FormDraft>)> {
        let mut forms = Vec::new();
        for modal in self.open_modals() {
            let form = match modal {
                // `App::keep_edit_form` keeps what it has.
                Modal::NewItem if self.is_editing() => None,
                Modal::NewItem => self.new_item_as_written().map(|form| {
                    let is_changed = form.is_changed();
                    let draft = is_changed.then_some(FormDraft::NewItem(form));
                    (new_item_key().to_string(), draft)
                }),
                Modal::RenameForm => self.rename_form.as_ref().map(|form| {
                    (
                        rename_key().to_string(),
                        form.is_changed().then(|| FormDraft::Rename {
                            text: form.text.clone(),
                        }),
                    )
                }),
                Modal::LinkForm => self.link_form.as_ref().map(|form| {
                    (
                        link_key(&form.item_key),
                        form.is_changed().then(|| FormDraft::Link {
                            item_key: form.item_key.clone(),
                            workspace: form.workspace.clone(),
                            tab: form.tab.clone(),
                            pane: form.pane.clone(),
                            agent: form.agent.clone(),
                            field: form.field,
                        }),
                    )
                }),
                Modal::ReworkForm => self.rework_form.as_ref().map(|form| {
                    let text = self.written_in(TextTarget::Rework).unwrap_or(&form.text);
                    let is_changed = text != form.opened_with;
                    let draft = is_changed.then(|| FormDraft::Rework {
                        item_key: form.item_key.clone(),
                        text: text.to_string(),
                    });
                    (rework_key(&form.item_key), draft)
                }),
                Modal::PromptForm => self.prompt_form.as_ref().map(|form| {
                    let text = self.written_in(TextTarget::Prompt).unwrap_or(&form.text);
                    let is_changed = text != form.opened_with;
                    let draft = is_changed.then(|| FormDraft::Prompt {
                        item_key: form.item_key.clone(),
                        text: text.to_string(),
                    });
                    (prompt_key(&form.item_key), draft)
                }),
                Modal::NoteForm => self.note_form.as_ref().map(|form| {
                    let text = self.written_in(TextTarget::Note).unwrap_or(&form.text);
                    let draft = (!text.is_empty()).then(|| FormDraft::Note {
                        item_key: form.item_key.clone(),
                        action: form.action,
                        text: text.to_string(),
                    });
                    (note_key(&form.item_key, form.action), draft)
                }),
                Modal::SprintForm => self.sprint_form.as_ref().map(|form| {
                    (
                        sprint_key().to_string(),
                        form.is_changed().then(|| FormDraft::Sprint {
                            days: form.days.clone(),
                            goal: form.goal.clone(),
                            mode: form.mode,
                            field: form.field,
                        }),
                    )
                }),
                Modal::SprintEditForm => self.sprint_edit_form.as_ref().map(|form| {
                    (
                        sprint_edit_key(form.sprint_id),
                        form.is_changed().then(|| FormDraft::SprintEdit {
                            sprint_id: form.sprint_id,
                            name: form.name.clone(),
                            days: form.days.clone(),
                            goal: form.goal.clone(),
                            field: form.field,
                        }),
                    )
                }),
                Modal::Planner => {
                    let text = self.written_in(TextTarget::Planner);
                    let text = text.unwrap_or(&self.planner.input);
                    let draft = (!text.is_empty()).then(|| FormDraft::Planner {
                        text: text.to_string(),
                    });
                    Some((planner_key().to_string(), draft))
                }
                Modal::SprintReview => self.sprint_review.as_ref().map(|view| {
                    let key = sprint_review_key(view.review.sprint.id);
                    let draft = view
                        .feedback_input
                        .as_ref()
                        .filter(|text| !text.is_empty())
                        .map(|text| FormDraft::SprintReview {
                            sprint_id: view.review.sprint.id,
                            text: text.clone(),
                        });
                    (key, draft)
                }),
                Modal::Retro => self.retro.as_ref().map(|view| {
                    let mut work = view.work.clone();
                    if let Some(text) = self.written_in(TextTarget::Retro) {
                        work.notes = RetroNotes::parse(text);
                        work.changed = true;
                    }
                    let sprint_id = view.retro.sprint.id;
                    let draft = FormDraft::of_retro(sprint_id, work, late);
                    (retro_key(sprint_id), draft)
                }),
                _ => None,
            };
            if let Some(form) = form {
                forms.push(form);
            }
        }
        forms
    }
}

impl App {
    /// Where the texts about the board on the screen are that are not saved.
    pub(super) fn texts(&self) -> Texts {
        match &self.joined {
            Some(joined) => Texts::of_joined(self.local(), joined.board(), &self.board),
            None => Texts {
                root: unsaved_dir(),
                board: self.board.clone(),
            },
        }
    }

    /// Keep what is in the open forms of this board and of the boards that were left until
    /// they are submitted or discarded.
    pub fn save_drafts(&mut self) {
        self.save_own_drafts();
        for app in self.left.values_mut() {
            app.save_own_drafts();
        }
    }

    pub(super) fn save_own_drafts(&mut self) {
        self.save_drafts_at(&self.texts().root);
    }

    fn save_drafts_at(&mut self, root: &Path) {
        self.keep_edit_form();
        let board = self.texts().board;
        let late = self.late_retro_draft.as_ref();
        let late = late.and_then(|(sprint_id, result)| Some((*sprint_id, result.as_ref().ok()?)));
        // The notes of a Retrospective stay when that closes.
        let closed = self.retro_work.iter().filter_map(|(sprint_id, work)| {
            let draft = FormDraft::of_retro(*sprint_id, work.clone(), late)?;
            Some((retro_key(*sprint_id), Some(draft)))
        });
        for (key, draft) in self.view.open_form_drafts(late).into_iter().chain(closed) {
            match draft {
                Some(draft) => {
                    let Ok(value) = serde_json::to_value(&draft) else {
                        continue;
                    };
                    let _ = save_form_draft(root, &board, &key, value);
                }
                // The form is back at the values it has without a draft, so
                // an old draft must not come back the next time it opens.
                None => {
                    let _ = remove_form_draft(root, &board, &key);
                }
            }
        }
    }

    pub(super) fn saved_draft(&self, key: &str) -> Option<FormDraft> {
        let Texts { root, board } = self.texts();
        let value = load_form_draft(&root, &board, key)?;
        serde_json::from_value(value).ok()
    }

    /// Keep this draft now, whether its form is open or not.
    pub(super) fn save_draft(&self, key: &str, draft: &FormDraft) {
        let Texts { root, board } = self.texts();
        if let Ok(value) = serde_json::to_value(draft) {
            let _ = save_form_draft(&root, &board, key, value);
        }
    }

    pub(super) fn discard_draft(&self, key: &str) {
        let Texts { root, board } = self.texts();
        let _ = remove_form_draft(&root, &board, key);
    }
}

#[cfg(test)]
mod tests {
    use crossterm::event::{KeyCode, KeyModifiers};

    use super::*;
    use crate::config::Config;
    use crate::domain::Status;
    use crate::service::{load_form_draft, remove_form_draft, save_form_draft};
    use crate::store::Store;
    use crate::tui::app::test_support::{app_in_review, load_all_items, sample_new_item, test_app};

    fn app_with_slug(slug: &str) -> App {
        let mut store = Store::open_in_memory().expect("store");
        let board = store
            .get_or_create_board(slug, "Demo", None)
            .expect("board");
        App::for_board(store, board, Config::default())
    }

    fn app_with_an_agent(slug: &str) -> App {
        let mut app = app_with_slug(slug);
        app.store
            .create_item(app.board.id, &sample_new_item("work"), None)
            .expect("item");
        app.store
            .move_item(app.board.id, "S-1", Status::Ready)
            .expect("ready");
        app.store
            .start_item_link(app.board.id, "S-1", "w1", "w1:p1", None, "dev")
            .expect("link");
        load_all_items(&mut app);
        app.select_item("S-1");
        app
    }

    #[test]
    fn a_restored_prompt_draft_stays_when_the_form_is_not_changed() {
        let slug = format!("s339-prompt-{}", std::process::id());
        let mut app = app_with_an_agent(&slug);
        let root = crate::config::unsaved_dir();
        let key = prompt_key("S-1");
        let old = FormDraft::Prompt {
            item_key: "S-1".to_string(),
            text: "restored prompt".to_string(),
        };
        let _ = remove_form_draft(&root, &app.board, &key);
        save_form_draft(&root, &app.board, &key, serde_json::to_value(&old).unwrap()).unwrap();

        app.open_prompt_form();
        assert_eq!(
            app.view.prompt_form.as_ref().unwrap().text,
            "restored prompt"
        );
        app.save_drafts_at(&root);

        let saved = load_form_draft(&root, &app.board, &key).expect("the restored draft is kept");
        assert_eq!(serde_json::from_value::<FormDraft>(saved).unwrap(), old);

        // Back to the blank prompt: the old draft goes.
        app.view.prompt_form.as_mut().unwrap().text.clear();
        app.save_drafts_at(&root);
        assert_eq!(load_form_draft(&root, &app.board, &key), None);
        let _ = remove_form_draft(&root, &app.board, &key);
    }

    #[test]
    fn a_restored_rework_draft_stays_when_the_form_is_not_changed() {
        let slug = format!("s339-rework-{}", std::process::id());
        let mut app = app_in_review(&slug);
        let root = crate::config::unsaved_dir();
        let key = rework_key("S-1");
        let old = FormDraft::Rework {
            item_key: "S-1".to_string(),
            text: "restored reason".to_string(),
        };
        let _ = remove_form_draft(&root, &app.board, &key);
        save_form_draft(&root, &app.board, &key, serde_json::to_value(&old).unwrap()).unwrap();

        app.open_rework_form();
        assert_eq!(
            app.view.rework_form.as_ref().unwrap().text,
            "restored reason"
        );
        app.save_drafts_at(&root);

        let saved = load_form_draft(&root, &app.board, &key).expect("the restored draft is kept");
        assert_eq!(serde_json::from_value::<FormDraft>(saved).unwrap(), old);

        // Back to the suggestion (empty here): the old draft goes.
        app.view.rework_form.as_mut().unwrap().text.clear();
        app.save_drafts_at(&root);
        assert_eq!(load_form_draft(&root, &app.board, &key), None);
        let _ = remove_form_draft(&root, &app.board, &key);
    }

    #[test]
    fn an_old_draft_is_removed_when_its_open_form_is_unchanged_again_at_exit() {
        let root = tempfile::tempdir().expect("tempdir");
        let mut app = test_app();
        let old = NewItemForm {
            title: "old title".to_string(),
            ..NewItemForm::default()
        };
        save_form_draft(
            root.path(),
            &app.board,
            new_item_key(),
            serde_json::to_value(FormDraft::NewItem(old.clone())).unwrap(),
        )
        .unwrap();
        let rename = serde_json::json!({"form": "rename", "text": "renamed"});
        save_form_draft(root.path(), &app.board, rename_key(), rename.clone()).unwrap();

        // Opening the form restores the old draft; the human clears it again.
        app.view.new_item = Some(old);
        for _ in 0.."old title".len() {
            app.handle_key(KeyCode::Backspace, KeyModifiers::NONE);
        }
        let form = app.view.new_item.as_ref().unwrap();
        assert_eq!(form.title, "");
        assert!(!form.is_changed());

        app.save_drafts_at(root.path());

        assert_eq!(
            load_form_draft(root.path(), &app.board, new_item_key()),
            None
        );
        assert_eq!(
            load_form_draft(root.path(), &app.board, rename_key()),
            Some(rename),
            "drafts of other forms stay"
        );
    }

    #[test]
    fn a_changed_open_form_is_saved_at_exit() {
        let root = tempfile::tempdir().expect("tempdir");
        let mut app = test_app();
        app.view.new_item = Some(NewItemForm::default());
        for character in "new title".chars() {
            app.handle_key(KeyCode::Char(character), KeyModifiers::NONE);
        }

        app.save_drafts_at(root.path());

        let saved =
            load_form_draft(root.path(), &app.board, new_item_key()).expect("the draft is kept");
        let saved: FormDraft = serde_json::from_value(saved).unwrap();
        assert_eq!(
            saved,
            FormDraft::NewItem(NewItemForm {
                title: "new title".to_string(),
                ..NewItemForm::default()
            })
        );
    }
}
