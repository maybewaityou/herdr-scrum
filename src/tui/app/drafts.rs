//! What the human has typed into a built-in form, kept until the form is submitted or
//! discarded, also if the board ends before that. The next time the form opens, it goes on
//! from there.

use std::path::Path;

use serde::{Deserialize, Serialize};

use super::App;
use super::forms::{LinkField, NewItemForm, NoteAction, SprintEditField, SprintField, SprintMode};
use super::view::{BoardView, Modal};
use crate::config::unsaved_dir;
use crate::service::{load_form_draft, remove_form_draft, save_form_draft};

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

impl BoardView {
    /// Every open built-in form that keeps a draft, topmost first: the key of
    /// its draft, and the draft if the form has something that was not submitted.
    fn open_form_drafts(&self) -> Vec<(String, Option<FormDraft>)> {
        let mut forms = Vec::new();
        for modal in self.open_modals() {
            let form = match modal {
                Modal::NewItem => self.new_item.as_ref().map(|form| {
                    (
                        new_item_key().to_string(),
                        form.is_changed().then(|| FormDraft::NewItem(form.clone())),
                    )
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
                    (
                        rework_key(&form.item_key),
                        form.is_changed().then(|| FormDraft::Rework {
                            item_key: form.item_key.clone(),
                            text: form.text.clone(),
                        }),
                    )
                }),
                Modal::PromptForm => self.prompt_form.as_ref().map(|form| {
                    (
                        prompt_key(&form.item_key),
                        form.is_changed().then(|| FormDraft::Prompt {
                            item_key: form.item_key.clone(),
                            text: form.text.clone(),
                        }),
                    )
                }),
                Modal::NoteForm => self.note_form.as_ref().map(|form| {
                    (
                        note_key(&form.item_key, form.action),
                        form.is_changed().then(|| FormDraft::Note {
                            item_key: form.item_key.clone(),
                            action: form.action,
                            text: form.text.clone(),
                        }),
                    )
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
                Modal::Planner => Some((
                    planner_key().to_string(),
                    (!self.planner.input.is_empty()).then(|| FormDraft::Planner {
                        text: self.planner.input.clone(),
                    }),
                )),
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
    /// Keep what is in the open forms of this board and of the boards that were left until
    /// they are submitted or discarded.
    pub fn save_drafts(&self) {
        let root = unsaved_dir();
        self.save_drafts_at(&root);
        for app in self.left.values() {
            app.save_drafts_at(&root);
        }
    }

    fn save_drafts_at(&self, root: &Path) {
        if self.is_joined() {
            return;
        }
        for (key, draft) in self.view.open_form_drafts() {
            match draft {
                Some(draft) => {
                    let Ok(value) = serde_json::to_value(&draft) else {
                        continue;
                    };
                    let _ = save_form_draft(root, &self.board, &key, value);
                }
                // The form is back at the values it opened with, so an old
                // draft must not come back the next time it opens.
                None => {
                    let _ = remove_form_draft(root, &self.board, &key);
                }
            }
        }
    }

    pub(super) fn saved_draft(&self, key: &str) -> Option<FormDraft> {
        if self.is_joined() {
            return None;
        }
        let value = load_form_draft(&unsaved_dir(), &self.board, key)?;
        serde_json::from_value(value).ok()
    }

    pub(super) fn discard_draft(&self, key: &str) {
        if self.is_joined() {
            return;
        }
        let _ = remove_form_draft(&unsaved_dir(), &self.board, key);
    }
}

#[cfg(test)]
mod tests {
    use crossterm::event::{KeyCode, KeyModifiers};

    use super::*;
    use crate::service::{load_form_draft, save_form_draft};
    use crate::tui::app::test_support::test_app;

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
