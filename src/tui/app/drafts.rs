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

impl FormDraft {
    fn key(&self) -> String {
        match self {
            Self::NewItem(_) => new_item_key().to_string(),
            Self::Rename { .. } => rename_key().to_string(),
            Self::Link { item_key, .. } => link_key(item_key),
            Self::Rework { item_key, .. } => rework_key(item_key),
            Self::Prompt { item_key, .. } => prompt_key(item_key),
            Self::Note {
                item_key, action, ..
            } => note_key(item_key, *action),
            Self::Sprint { .. } => sprint_key().to_string(),
            Self::SprintEdit { sprint_id, .. } => sprint_edit_key(*sprint_id),
            Self::Planner { .. } => planner_key().to_string(),
            Self::SprintReview { sprint_id, .. } => sprint_review_key(*sprint_id),
        }
    }
}

impl BoardView {
    /// The draft of the topmost open form that has something in it that was not submitted.
    pub(super) fn form_draft(&self) -> Option<FormDraft> {
        for modal in self.open_modals() {
            let draft = match modal {
                Modal::NewItem => self
                    .new_item
                    .as_ref()
                    .filter(|form| form.is_changed())
                    .cloned()
                    .map(FormDraft::NewItem),
                Modal::RenameForm => self
                    .rename_form
                    .as_ref()
                    .filter(|form| form.is_changed())
                    .map(|form| FormDraft::Rename {
                        text: form.text.clone(),
                    }),
                Modal::LinkForm => self
                    .link_form
                    .as_ref()
                    .filter(|form| form.is_changed())
                    .map(|form| FormDraft::Link {
                        item_key: form.item_key.clone(),
                        workspace: form.workspace.clone(),
                        tab: form.tab.clone(),
                        pane: form.pane.clone(),
                        agent: form.agent.clone(),
                        field: form.field,
                    }),
                Modal::ReworkForm => self
                    .rework_form
                    .as_ref()
                    .filter(|form| form.is_changed())
                    .map(|form| FormDraft::Rework {
                        item_key: form.item_key.clone(),
                        text: form.text.clone(),
                    }),
                Modal::PromptForm => self
                    .prompt_form
                    .as_ref()
                    .filter(|form| form.is_changed())
                    .map(|form| FormDraft::Prompt {
                        item_key: form.item_key.clone(),
                        text: form.text.clone(),
                    }),
                Modal::NoteForm => self
                    .note_form
                    .as_ref()
                    .filter(|form| form.is_changed())
                    .map(|form| FormDraft::Note {
                        item_key: form.item_key.clone(),
                        action: form.action,
                        text: form.text.clone(),
                    }),
                Modal::SprintForm => self
                    .sprint_form
                    .as_ref()
                    .filter(|form| form.is_changed())
                    .map(|form| FormDraft::Sprint {
                        days: form.days.clone(),
                        goal: form.goal.clone(),
                        mode: form.mode,
                        field: form.field,
                    }),
                Modal::SprintEditForm => self
                    .sprint_edit_form
                    .as_ref()
                    .filter(|form| form.is_changed())
                    .map(|form| FormDraft::SprintEdit {
                        sprint_id: form.sprint_id,
                        name: form.name.clone(),
                        days: form.days.clone(),
                        goal: form.goal.clone(),
                        field: form.field,
                    }),
                Modal::Planner => (!self.planner.input.is_empty()).then(|| FormDraft::Planner {
                    text: self.planner.input.clone(),
                }),
                Modal::SprintReview => self.sprint_review.as_ref().and_then(|view| {
                    let text = view
                        .feedback_input
                        .as_ref()
                        .filter(|text| !text.is_empty())?;
                    Some(FormDraft::SprintReview {
                        sprint_id: view.review.sprint.id,
                        text: text.clone(),
                    })
                }),
                _ => None,
            };
            if draft.is_some() {
                return draft;
            }
        }
        None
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
        let Some(draft) = self.view.form_draft() else {
            return;
        };
        let Ok(value) = serde_json::to_value(&draft) else {
            return;
        };
        let _ = save_form_draft(root, &self.board, &draft.key(), value);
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
