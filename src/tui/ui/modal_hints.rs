//! What the keys do while an overlay is open. The footer is the only place that
//! shows them, so an overlay does not name them again.

use crossterm::event::{KeyCode, KeyModifiers};

use super::help::{Hint, overlay_key, press};
use crate::domain::ScrumEvent;
use crate::service::Round;
use crate::service::away::SendAway;
use crate::service::edit_elsewhere::KeptEdit;
use crate::tui::app::{
    BoardView, EDIT_ON_BOARD, KeyAction, LinkField, MachineField, MachinePicker, Modal,
    NewItemField, NewItemForm, NoteAction, PushField, PushShows, RetroView, ReworkField,
    SprintEditField, SprintField, SprintMode, StartField, TakeBackDialog, Target,
};

/// The keys as the footer shows them, what they do, and which of them a click is.
type Key<'a> = (&'a str, &'static str, Option<Target>);

const ENTER: Option<Target> = press(KeyCode::Enter);
const ESC: Option<Target> = press(KeyCode::Esc);

const SCROLL: Key<'static> = ("↑/↓", "Scroll", None);
const CHOOSE: Key<'static> = ("↑/↓", "Choose", None);
/// Where the keyboard types, `q` is a letter, so only Esc closes.
const CLOSE: Key<'static> = ("Esc", "Close", ESC);
const CANCEL: Key<'static> = ("Esc", "Cancel", ESC);
/// How the selected Machine is shown.
const LOOK: Key<'static> = ("Ctrl-E", "Edit", control('e'));
/// Something was entered in the form, so the first Esc only asks. So does a click.
const DISCARD: Key<'static> = ("Esc Esc", "Discard", ESC);
/// The key opens the editor, and a click the Text Box, so this names neither. Where Enter sends the
/// text, a button has it instead.
pub(super) const EDIT_TEXT: &str = "Edit text";
/// It has asked, or there is nothing to lose.
const DISCARD_NOW: Key<'static> = ("Esc", "Discard", ESC);

const fn letter(letter: char) -> Option<Target> {
    press(KeyCode::Char(letter))
}

const fn control(letter: char) -> Option<Target> {
    Some(Target::Key(KeyCode::Char(letter), KeyModifiers::CONTROL))
}

/// Esc and the key of `[keys] quit`, which does the same where the keyboard is not
/// typing text: `q/Esc`, or just `Esc` when `quit` has no key.
fn quit_and_esc(view: &BoardView) -> String {
    match view.keymap.key(KeyAction::Quit) {
        Some(key) if key != "Esc" => format!("{key}/Esc"),
        _ => "Esc".to_string(),
    }
}

/// The keys that answer a confirmation with no: `n`, then the key of `[keys] quit`
/// if it is another one, then `Esc`.
fn no_keys(view: &BoardView) -> String {
    let mut keys = vec!["n".to_string()];
    if let Some(key) = view.keymap.key(KeyAction::Quit)
        && key != "n"
        && key != "Esc"
    {
        keys.push(key);
    }
    keys.push("Esc".to_string());
    keys.join("/")
}

/// The keys of `modal` in its present state, the most useful first, and the one
/// that closes it or goes one step back. `scrolls` says whether it has more text
/// than it can show.
pub(super) fn modal_hints(view: &BoardView, modal: Modal, scrolls: bool) -> (Vec<Hint>, Hint) {
    let is_joined = view.joined.is_some();
    let reload = overlay_key(&view.keymap, KeyAction::Reload);
    let edit = overlay_key(&view.keymap, KeyAction::Edit);
    let help = overlay_key(&view.keymap, KeyAction::Help);
    let boards = overlay_key(&view.keymap, KeyAction::Boards);
    let other_boards = boards.map_or("⏎".to_string(), |key| format!("{key}/⏎"));
    let quit_esc = quit_and_esc(view);
    let no_esc = no_keys(view);
    let close_help = help
        .as_deref()
        .map_or_else(|| quit_esc.clone(), |key| format!("{key}/{quit_esc}"));
    let close_q: Key<'_> = (quit_esc.as_str(), "Close", ESC);
    let cancel_q: Key<'_> = (quit_esc.as_str(), "Cancel", ESC);
    let no_q: Key<'_> = (no_esc.as_str(), "No", ESC);
    let (keys, close): (Vec<Key<'_>>, Key<'_>) = match modal {
        _ if view.form_waits(modal).is_some() => (vec![SCROLL], CLOSE),
        Modal::More => (vec![CHOOSE, ("⏎", "Select", ENTER)], close_q),
        Modal::EditConflict => {
            let kept = view.conflict.as_ref().map(|dialog| &dialog.kept);
            let again = kept.is_some_and(KeptEdit::is_complete);
            let again = again.then_some(("y", "Send mine", letter('y')));
            let others = [
                ("e", "Go on editing", letter('e')),
                ("x", "Discard mine", letter('x')),
                SCROLL,
            ];
            let keys = again.into_iter().chain(others).collect();
            (keys, (quit_esc.as_str(), "Later", ESC))
        }
        Modal::ClickQuestion => {
            let question = view.click_question.as_ref();
            let yes = question.map_or("", |it| it.yes);
            // Before the editor, because whoever clicks may have no keyboard.
            let form = question.filter(|it| it.has_form);
            let form = form.map(|_| ("b", "Edit on the board", press(EDIT_ON_BOARD)));
            let keys = form.into_iter().chain([("y", yes, letter('y'))]);
            (keys.collect(), no_q)
        }
        Modal::TextBox => (
            vec![
                ("Ctrl-S", "Done", control('s')),
                ("Ctrl-E", "Open in editor", control('e')),
            ],
            DISCARD_NOW,
        ),
        Modal::PlannerPreview => (
            vec![("y/⏎", "Create sprint", letter('y')), SCROLL],
            (no_esc.as_str(), "Back", ESC),
        ),
        Modal::Planner => {
            let mut keys = vec![("Ctrl-L", "Clear chat", control('l')), SCROLL];
            if !view.planner.busy {
                keys.splice(
                    0..0,
                    [
                        ("⏎", "Send", ENTER),
                        ("Ctrl-G", "Generate plan", control('g')),
                    ],
                );
            }
            (keys, CLOSE)
        }
        Modal::Help => (vec![SCROLL], (close_help.as_str(), "Close", ESC)),
        Modal::Burndown | Modal::Cfd => (Vec::new(), close_q),
        Modal::Flow => (vec![SCROLL], close_q),
        Modal::Swimlane => (vec![("g", "Change grouping", letter('g'))], close_q),
        Modal::SprintReview => sprint_review_keys(view, &quit_esc, &no_esc),
        Modal::Retro => retro_keys(view, &quit_esc, &no_esc),
        Modal::FollowUps => follow_up_keys(view, &quit_esc),
        Modal::Standup => {
            let write = (!is_joined).then_some(("w", "Write Markdown", letter('w')));
            let keys = write
                .into_iter()
                .chain([SCROLL, ("r", "Refresh", letter('r'))]);
            (keys.collect(), close_q)
        }
        Modal::ItemDetail => {
            let target = letter(view.keymap.get(KeyAction::Reload));
            let refresh = reload.as_deref().map(|key| (key, "Refresh", target));
            // The line of the board has this for some items only, and not if it is narrow.
            let detail = view.item_detail.as_ref();
            let can_edit = detail.is_some_and(|detail| detail.item.archived_at.is_none())
                && !view.read_only()
                && view.offers(KeyAction::Edit);
            let target = letter(view.keymap.get(KeyAction::Edit));
            let edit = edit.as_deref().filter(|_| can_edit);
            let edit = edit.map(|key| (key, "Edit", target));
            let keys = edit.into_iter().chain([SCROLL]).chain(refresh);
            (keys.collect(), close_q)
        }
        Modal::PendingDone => (vec![("y", "Accept", letter('y')), SCROLL], no_q),
        Modal::Round => round_keys(view, &quit_esc, &no_esc),
        Modal::PendingArchive => (vec![("y", "Archive", letter('y'))], no_q),
        Modal::PendingUnplan => (vec![("y", "To backlog", letter('y'))], no_q),
        Modal::PromptPreview => (vec![SCROLL], close_q),
        Modal::PendingUnlink => (vec![("y", "Unlink", letter('y'))], no_q),
        Modal::BatchMove | Modal::MovePicker => (vec![CHOOSE, ("⏎", "Move", ENTER)], cancel_q),
        Modal::Dependencies => {
            let mut keys = vec![("Space", "Add / remove", letter(' ')), CHOOSE];
            let picker = view.dependency_picker.as_ref();
            if picker.is_some_and(|picker| !picker.filter.is_empty()) {
                keys.push(("Ctrl-U", "Clear filter", control('u')));
            }
            (keys, ("⏎/Esc", "Close", ESC))
        }
        Modal::Machines => {
            let choices = view.machine_picker.as_ref().map(MachinePicker::choices);
            let has_choices = choices.is_some_and(|choices| !choices.is_empty());
            let assign = has_choices.then_some([CHOOSE, ("⏎", "Assign", ENTER)]);
            let selected = view.machine_picker.as_ref().and_then(MachinePicker::known);
            let look = selected.map(|_| LOOK);
            let away = selected.and_then(|name| away_key(view, name));
            let keys = assign.into_iter().flatten().chain(look).chain(away);
            (keys.collect(), CANCEL)
        }
        Modal::TakeBack => match &view.take_back {
            Some(TakeBackDialog {
                there: Some(there), ..
            }) => {
                let away = away_key(view, &there.machine);
                let keys = [("y", "Take back", letter('y')), LOOK]
                    .into_iter()
                    .chain(away);
                (keys.collect(), no_q)
            }
            _ => (Vec::new(), close_q),
        },
        Modal::Away => {
            let plan = view.away.as_ref().map(|dialog| &dialog.plan);
            let keys = if plan.is_some_and(SendAway::hands_over) {
                vec![
                    ("y", "Hand over", letter('y')),
                    ("k", "Keep them there", letter('k')),
                    SCROLL,
                ]
            } else {
                vec![("y", "Send away", letter('y')), SCROLL]
            };
            (keys, no_q)
        }
        Modal::Dropdown => (vec![CHOOSE, ("⏎", "Select", ENTER)], cancel_q),
        Modal::MachineForm => {
            let form = view.machine_form.as_ref();
            let enter = form.and_then(|form| match form.field {
                MachineField::Alias => None,
                MachineField::Color => Some("Open list"),
                MachineField::Save => Some("Save"),
                MachineField::Cancel => Some("Cancel"),
            });
            let mut keys = form_keys(enter);
            if form.is_some_and(|form| form.field == MachineField::Cancel) {
                // Enter discards what was entered without asking. A click must not.
                keys[0].2 = ESC;
            }
            (keys, CANCEL)
        }
        Modal::StartForm => {
            let form = view.start_form.as_ref();
            let enter = form.map(|form| match form.field {
                StartField::Agent => "Open list",
                StartField::DryRun => "Change",
                StartField::Start if form.only_queues() => "Put in the queue",
                StartField::Start => "Start",
            });
            (form_keys(enter), CANCEL)
        }
        Modal::LinkForm => {
            let form = view.link_form.as_ref();
            let done = form.is_some_and(|form| form.field == LinkField::Link);
            (form_keys(done.then_some("Link")), CANCEL)
        }
        Modal::ReworkForm => {
            let field = view.rework_form.as_ref().map(|form| form.field);
            let enter = field.map(|field| match field {
                ReworkField::Reason => EDIT_TEXT,
                ReworkField::Send => "Return for rework",
            });
            let mut keys = form_keys(enter);
            keys.push(SCROLL);
            (keys, CANCEL)
        }
        Modal::PromptForm => (vec![("⏎", "Send", ENTER)], CANCEL),
        Modal::NoteForm => {
            let blocks = view.note_form.as_ref().map(|form| form.action) == Some(NoteAction::Block);
            let enter = if blocks { "Block" } else { "Unblock" };
            (vec![("⏎", enter, ENTER)], CANCEL)
        }
        Modal::RenameForm => (vec![("⏎", "Save", ENTER)], CANCEL),
        Modal::NewItem => {
            let form = view.new_item.as_ref();
            let edited = form.and_then(NewItemForm::edited_key);
            let keys = match form.map(|form| form.field) {
                Some(field) if field.is_select() => {
                    let mut keys = form_keys(Some("Open list"));
                    keys.insert(1, ("←/→", "Change", None));
                    keys
                }
                Some(field) if field.is_long_text() => form_keys(Some(EDIT_TEXT)),
                Some(NewItemField::Create) if edited.is_some() => form_keys(Some("Save")),
                Some(NewItemField::Create) => form_keys(Some("Create item")),
                _ => form_keys(None),
            };
            (keys, CANCEL)
        }
        Modal::SprintForm => {
            let form = view.sprint_form.as_ref();
            let keys = match form.map(|form| (form.field, form.mode)) {
                Some((SprintField::Mode, _)) => {
                    let mut keys = form_keys(Some("Change mode"));
                    keys[0].0 = "⏎/←/→";
                    keys
                }
                Some((SprintField::Start, SprintMode::StartNow)) => form_keys(Some("Start sprint")),
                Some((SprintField::Start, SprintMode::PlanOnly)) => form_keys(Some("Plan sprint")),
                _ => form_keys(None),
            };
            (keys, CANCEL)
        }
        Modal::SprintEditForm => {
            let form = view.sprint_edit_form.as_ref();
            let done = form.is_some_and(|form| form.field == SprintEditField::Save);
            (form_keys(done.then_some("Save")), CANCEL)
        }
        Modal::PendingCloseSprint => (
            vec![
                ("y", "Close sprint", letter('y')),
                ("g", "Change goal outcome", letter('g')),
            ],
            no_q,
        ),
        Modal::SprintHistory => (vec![CHOOSE, ("⏎", "View", ENTER)], close_q),
        Modal::Boards => (vec![CHOOSE, ("⏎", "Switch", ENTER)], close_q),
        Modal::Push => push_keys(view, &quit_esc, &no_esc),
        Modal::EventPrompt => {
            let event = view.event_prompt.as_ref().map(|prompt| prompt.event);
            let keys = if event == Some(ScrumEvent::SprintReview) {
                vec![
                    ("y/⏎", "Sprint Review", letter('y')),
                    ("s", "Skip to Retrospective", letter('s')),
                ]
            } else {
                vec![("y/⏎", "Retrospective", letter('y'))]
            };
            (keys, (no_esc.as_str(), "Later", ESC))
        }
        Modal::Deleted => {
            let has_others = !view.boards.is_empty();
            let keys = has_others.then_some((other_boards.as_str(), "Other boards", ENTER));
            (
                keys.into_iter().collect(),
                (quit_esc.as_str(), "Quit", None),
            )
        }
    };
    // Without an input on top, Esc does the same as always, even if a plan has arrived
    // and covers the question.
    let close = match (view.has_unsaved_input(), view.asks_to_discard) {
        (false, _) => close,
        (true, false) => DISCARD,
        (true, true) => DISCARD_NOW,
    };
    let hint = |(keys, description, target): Key| Hint {
        keys: keys.to_string(),
        description,
        target,
    };
    let keys = keys.into_iter().filter(|key| scrolls || *key != SCROLL);
    (keys.map(hint).collect(), hint(close))
}

/// What the key for it does with the Machine `name`. This computer cannot go away, and without a
/// Hub there is nobody that it could give items to.
fn away_key(view: &BoardView, name: &str) -> Option<Key<'static>> {
    let hub = view.hub.as_ref()?;
    let machine = hub.machine(name).filter(|_| !hub.is_this(name))?;
    let does = match machine.away {
        Some(_) => "It is back",
        None => "Take it out",
    };
    Some(("Ctrl-O", does, control('o')))
}

/// The keys to go through a form. `enter` is what Enter does in the present field,
/// unless it only goes on to the next one.
fn form_keys(enter: Option<&'static str>) -> Vec<Key<'static>> {
    let previous = ("Shift-Tab", "Previous field", press(KeyCode::BackTab));
    match enter {
        Some(enter) => vec![
            ("⏎", enter, ENTER),
            ("Tab", "Next field", press(KeyCode::Tab)),
            previous,
        ],
        None => vec![("Tab/⏎", "Next field", press(KeyCode::Tab)), previous],
    }
}

fn round_keys<'a>(view: &BoardView, quit_esc: &'a str, no_esc: &'a str) -> (Vec<Key<'a>>, Key<'a>) {
    let dialog = view.round_dialog.as_ref();
    let Some(dialog) = dialog.filter(|dialog| dialog.round.is_open()) else {
        return (Vec::new(), (quit_esc, "Close", ESC));
    };
    let is_queued = dialog.round.is_queued();
    let cancel = match dialog.round {
        Round::Review(_) => "Cancel the review",
        Round::Merge(_) if is_queued => "Leave the queue",
        Round::Merge(_) => "Cancel the merge",
        Round::Start(_) if is_queued => "Leave the queue",
        Round::Start(_) | Round::Dispatch { .. } => "Cancel the start",
    };
    if dialog.confirms {
        return (vec![("y", cancel, letter('y'))], (no_esc, "No", ESC));
    }
    let mut keys = vec![("c", cancel, letter('c'))];
    // There may be nobody to go to yet.
    if dialog.round.has_agent() {
        keys.push(("f", "Focus", letter('f')));
    }
    (keys, (quit_esc, "Close", ESC))
}

fn push_keys<'a>(view: &BoardView, quit_esc: &'a str, no_esc: &'a str) -> (Vec<Key<'a>>, Key<'a>) {
    let dialog = view.push_dialog.as_ref();
    let Some(dialog) = dialog.filter(|dialog| dialog.has_choice()) else {
        return (vec![SCROLL], (quit_esc, "Close", ESC));
    };
    let (go, close): (Key<'_>, Key<'_>) = match dialog.shows {
        PushShows::Failed { .. } => (("r", "Try again", letter('r')), (quit_esc, "Close", ESC)),
        _ => (("y", "Push", letter('y')), (no_esc, "Cancel", ESC)),
    };
    let enter = match dialog.field {
        PushField::Close => close.1,
        PushField::Go => go.1,
    };
    let other = ("Tab", "Other button", press(KeyCode::Tab));
    (vec![go, ("⏎", enter, ENTER), other, SCROLL], close)
}

/// While the human decides about a document that exists already.
fn existing_document_keys<'a>(no_esc: &'a str) -> (Vec<Key<'a>>, Key<'a>) {
    let keys = vec![
        ("y", "Overwrite", letter('y')),
        ("k", "Keep, counts as held", letter('k')),
    ];
    (keys, (no_esc, "Cancel", ESC))
}

fn sprint_review_keys<'a>(
    view: &BoardView,
    quit_esc: &'a str,
    no_esc: &'a str,
) -> (Vec<Key<'a>>, Key<'a>) {
    let review = view.sprint_review.as_ref();
    if review.is_some_and(|review| review.feedback_input.is_some()) {
        return (vec![("⏎", "Add", ENTER)], CANCEL);
    }
    if review.is_some_and(|review| review.existing.is_some()) {
        return existing_document_keys(no_esc);
    }
    if view.joined.is_some() {
        return (
            vec![SCROLL, ("r", "Refresh", letter('r'))],
            (quit_esc, "Close", ESC),
        );
    }
    let keys = vec![
        ("a", "Add feedback", letter('a')),
        ("w", "Write docs/review", letter('w')),
        SCROLL,
        ("r", "Refresh", letter('r')),
    ];
    (keys, (quit_esc, "Close", ESC))
}

fn retro_keys<'a>(view: &BoardView, quit_esc: &'a str, no_esc: &'a str) -> (Vec<Key<'a>>, Key<'a>) {
    let retro = view.retro.as_ref();
    if retro.is_some_and(|retro| retro.existing.is_some()) {
        return existing_document_keys(no_esc);
    }
    if retro.is_some_and(|retro| retro.asks_to_discard_notes) {
        let keys = vec![("y", "Discard notes", letter('y'))];
        return (keys, (no_esc, "No", ESC));
    }
    if view.joined.is_some() {
        return (
            vec![SCROLL, ("r", "Refresh", letter('r'))],
            (quit_esc, "Close", ESC),
        );
    }
    // A narrow window only has the first ones, and with these two a finger gets from nothing to the
    // document. To discard the notes there is a button in the overlay as well.
    let mut keys = vec![("e", "Edit", letter('e')), ("w", "Write", letter('w'))];
    if !retro.is_some_and(|retro| retro.work.drafting) {
        keys.push(("d", "Draft", letter('d')));
    }
    if retro.is_some_and(|retro| !retro.work.notes.actions.is_empty()) {
        keys.push(("Tab/Space", "Actions", None));
    }
    if retro.is_some_and(RetroView::can_discard_notes) {
        keys.push(("x", "Discard", letter('x')));
    }
    keys.extend([SCROLL, ("r", "Refresh", letter('r'))]);
    (keys, (quit_esc, "Close", ESC))
}

fn follow_up_keys<'a>(view: &BoardView, quit_esc: &'a str) -> (Vec<Key<'a>>, Key<'a>) {
    let mut keys = Vec::new();
    if view.selected_follow_up().is_some() {
        keys = vec![
            ("n", "New item from it", letter('n')),
            ("x", "Dismiss", letter('x')),
            CHOOSE,
        ];
        if view.joined.is_some() {
            keys = vec![CHOOSE];
        }
    }
    let all = view.follow_up_list.as_ref().is_some_and(|list| list.all);
    let show = if all { "Open only" } else { "Show all" };
    keys.push(("a", show, letter('a')));
    (keys, (quit_esc, "Close", ESC))
}

#[cfg(test)]
pub(super) mod tests {
    use super::*;

    use std::cell::Cell;

    use crossterm::event::{KeyCode, KeyModifiers};
    use jiff::Timestamp;

    use crate::domain::{
        Away, CfdPoint, EditedField, GoalProgress, HubLink, ItemEdit, ItemReview, Presence,
        ReviewState, Sprint, SprintSnapshot, Status,
    };
    use crate::service::Recipient;
    use crate::service::away::SendAway;
    use crate::service::edit_elsewhere::{Conflict, Wish};
    use crate::service::increment::SprintReview;
    use crate::service::push::PushPlan;
    use crate::service::push_apart::Said;
    use crate::service::retro::ProposedAction;
    use crate::service::take_back::TakeBack;
    use crate::service::unpushed::{MergedItem, Unpushed};
    use crate::service::{ScopeChange, StandupReport};
    use crate::tui::app::test_support::test_app;
    use crate::tui::app::{
        App, AwayDialog, BatchMovePicker, BoardList, BurndownView, CfdView, ChatRole,
        ClickQuestion, CloseSprintPreview, ConflictDialog, DependencyPicker, FlowView,
        FollowUpsView, ItemDetailView, Keymap, LinkField, LinkForm, MachineForm, MachinePicker,
        MovePicker, NewItemField, NewItemForm, NoteForm, PendingArchive, PendingUnplan,
        PlannerPreview, PromptForm, PromptPreview, PushDialog, RenameForm, ReworkField, ReworkForm,
        RoundDialog, SprintEditField, SprintEditForm, SprintEventPrompt, SprintField, SprintForm,
        SprintHistory, SprintMode, SprintReviewView, SprintView, StandupView, StartField,
        StartForm, StartMode, SwimlaneGroup, SwimlaneView, TextBox, TextTarget,
    };
    use crate::tui::ui::i18n::{Locale, TEST_LOCALE, tr};
    use crate::tui::ui::test_support::*;
    use crate::tui::ui::{StatusText, draw, status_text};

    /// All of them, in the order of the enum.
    pub(in crate::tui::ui) const MODALS: [Modal; 45] = [
        Modal::More,
        Modal::ClickQuestion,
        Modal::TextBox,
        Modal::PlannerPreview,
        Modal::Planner,
        Modal::Help,
        Modal::Burndown,
        Modal::Cfd,
        Modal::Flow,
        Modal::Swimlane,
        Modal::SprintReview,
        Modal::Retro,
        Modal::FollowUps,
        Modal::Standup,
        Modal::ItemDetail,
        Modal::PendingDone,
        Modal::Round,
        Modal::PendingArchive,
        Modal::PendingUnplan,
        Modal::PromptPreview,
        Modal::PendingUnlink,
        Modal::EditConflict,
        Modal::BatchMove,
        Modal::MovePicker,
        Modal::Dependencies,
        Modal::Dropdown,
        Modal::MachineForm,
        Modal::Away,
        Modal::Machines,
        Modal::TakeBack,
        Modal::StartForm,
        Modal::LinkForm,
        Modal::ReworkForm,
        Modal::PromptForm,
        Modal::NoteForm,
        Modal::RenameForm,
        Modal::NewItem,
        Modal::SprintForm,
        Modal::SprintEditForm,
        Modal::PendingCloseSprint,
        Modal::SprintHistory,
        Modal::Boards,
        Modal::Push,
        Modal::EventPrompt,
        Modal::Deleted,
    ];

    /// Open `modal` as the board does, and say what the footer has to show then.
    /// A new overlay also belongs into [`MODALS`]. What a human could have written in it
    /// is in Chinese, for the search for fixed text in English.
    pub(in crate::tui::ui) fn open(view: &mut BoardView, modal: Modal) -> &'static str {
        let key = || "S-1".to_string();
        let sprint = Sprint {
            name: "第1期".to_string(),
            ..burndown_sprint()
        };
        match modal {
            Modal::More => {
                view.more = Some(view.new_more());
                "↑/↓ Choose  • ⏎ Select  • q/Esc Close"
            }
            Modal::ClickQuestion => {
                view.click_question = Some(ClickQuestion {
                    text: status_text!("Archive {}?", "S-1"),
                    yes: "Archive",
                    key: (KeyCode::Char('A'), KeyModifiers::SHIFT),
                    over: None,
                    has_form: false,
                });
                "y Archive  • n/q/Esc No"
            }
            Modal::TextBox => {
                // Over the form that the text belongs to.
                open(view, Modal::NewItem);
                let target = TextTarget::NewItem(NewItemField::Description);
                view.text_box = Some(TextBox::new(target, &"会重试\n".repeat(40)));
                "Ctrl-S Done  • Ctrl-E Open in editor  • Esc Discard"
            }
            Modal::PlannerPreview => {
                view.planner_open = true;
                let items = [r#"{"title":"做表单","kind":"story"}"#; 8].join(",");
                let plan = format!(r#"{{"days":7,"items":[{items}]}}"#);
                view.planner_preview = Some(PlannerPreview {
                    plan: crate::service::parse_plan(&plan, 14).expect("plan"),
                    warnings: Vec::new(),
                    scroll: Default::default(),
                });
                "y/⏎ Create sprint  • n/q/Esc Back"
            }
            Modal::Planner => {
                view.planner_open = true;
                view.planner.say(ChatRole::User, "登录\n".repeat(8));
                "⏎ Send  • Ctrl-G Generate plan  • Ctrl-L Clear chat  • Esc Close"
            }
            Modal::Help => {
                view.help_open = true;
                "↑/↓ Scroll  • ?/q/Esc Close"
            }
            Modal::Burndown => {
                let snapshot = |(day, remaining, done): (&str, _, _)| SprintSnapshot {
                    sprint_id: 1,
                    day: day.to_string(),
                    remaining_points: remaining,
                    done_points: done,
                };
                view.burndown = Some(BurndownView {
                    sprint,
                    snapshots: [("2026-12-01", 18, 0), ("2026-12-03", 12, 8)]
                        .map(snapshot)
                        .into(),
                    today: "2026-12-03".parse().expect("date"),
                });
                "q/Esc Close"
            }
            Modal::Cfd => {
                let points = vec![CfdPoint {
                    day: "2026-12-01".to_string(),
                    counts: vec![(Status::Ready, 1)],
                }];
                view.cfd = Some(CfdView { sprint, points });
                "q/Esc Close"
            }
            Modal::Flow => {
                view.flow = Some(FlowView {
                    sprint,
                    report: crate::service::flow::FlowReport {
                        items: Vec::new(),
                        summary: Default::default(),
                        machines: Vec::new(),
                        merge_capacity: Default::default(),
                    },
                    scroll: Default::default(),
                });
                "q/Esc Close"
            }
            Modal::Swimlane => {
                view.swimlane = Some(SwimlaneView {
                    items: view.items.clone(),
                    filter: String::new(),
                    hidden: 0,
                    group_by: SwimlaneGroup::Kind,
                });
                "g Change grouping  • q/Esc Close"
            }
            Modal::SprintReview => {
                view.sprint_review = Some(SprintReviewView {
                    review: SprintReview {
                        sprint,
                        product_goal: None,
                        goal_progress: GoalProgress::default(),
                        increment: Vec::new(),
                        increment_points: 0,
                        excluded: Vec::new(),
                        unfinished: Vec::new(),
                        feedback: Vec::new(),
                        follow_ups: Vec::new(),
                        tag: None,
                    },
                    scroll: Default::default(),
                    feedback_input: None,
                    existing: None,
                    retro_next: false,
                    message: None,
                });
                "a Add feedback  • w Write docs/review  • r Refresh  • q/Esc Close"
            }
            Modal::Retro => {
                view.retro = Some(retro_view());
                "e Edit  • w Write  • d Draft  • ↑/↓ Scroll  • r Refresh  • q/Esc Close"
            }
            Modal::FollowUps => {
                view.follow_ups = vec![follow_up(1, "S-1", "重试没有上限")];
                view.follow_up_list = Some(FollowUpsView::default());
                "n New item from it  • x Dismiss  • ↑/↓ Choose  • a Show all  • q/Esc Close"
            }
            Modal::Standup => {
                view.standup = Some(StandupView {
                    report: StandupReport {
                        generated_at: "2026-12-10T09:41:00Z".to_string(),
                        since: "2026-12-09T09:41:00Z".to_string(),
                        yesterday: Vec::new(),
                        today: Vec::new(),
                        blockers: Vec::new(),
                        sprint_goal: None,
                    },
                    scroll: Default::default(),
                    message: None,
                });
                "w Write Markdown  • r Refresh  • q/Esc Close"
            }
            Modal::ItemDetail => {
                view.item_detail = Some(ItemDetailView {
                    item: view.items[0].clone(),
                    events: Vec::new(),
                    scroll: Default::default(),
                });
                "e Edit  • r Refresh  • q/Esc Close"
            }
            Modal::PendingDone => {
                view.items[0].acceptance = Some("- 会重试\n".repeat(6));
                view.pending_done = Some(key());
                "y Accept  • n/q/Esc No"
            }
            Modal::Round => {
                view.round_dialog = Some(RoundDialog {
                    item_key: key(),
                    round: Round::Review(ItemReview {
                        reviewer_agent: "甲".to_string(),
                        agent_kind: None,
                        instead_of: None,
                        ..finished_review(ReviewState::Pending)
                    }),
                    confirms: false,
                });
                "c Cancel the review  • f Focus  • q/Esc Close"
            }
            Modal::PendingArchive => {
                view.pending_archive = Some(PendingArchive {
                    keys: vec![key()],
                    active: vec![(key(), Status::Review)],
                    restoring: Vec::new(),
                });
                "y Archive  • n/q/Esc No"
            }
            Modal::PendingUnplan => {
                let mut item = view.items[0].clone();
                item.sprint_id = Some(sprint.id);
                let change = ScopeChange::of([&item], &sprint);
                view.pending_unplan = Some(PendingUnplan { sprint, change });
                "y To backlog  • n/q/Esc No"
            }
            Modal::PromptPreview => {
                let text = "简报\n".repeat(60);
                view.prompt_preview = Some(PromptPreview {
                    text,
                    scroll: Default::default(),
                });
                "↑/↓ Scroll  • q/Esc Close"
            }
            Modal::PendingUnlink => {
                view.pending_unlink = Some(key());
                "y Unlink  • n/q/Esc No"
            }
            Modal::EditConflict => {
                view.conflict = Some(ConflictDialog {
                    item_key: key(),
                    kept: KeptEdit {
                        wish: Wish {
                            edit: ItemEdit::default(),
                            seen: ItemEdit::default(),
                            text: String::new(),
                        },
                        conflicts: vec![Conflict {
                            field: EditedField::Description,
                            now: Some("主机上的内容\n".repeat(60)),
                            mine: "我写的".to_string(),
                        }],
                    },
                    scroll: Default::default(),
                });
                "y Send mine  • e Go on editing  • x Discard mine  • ↑/↓ Scroll  • q/Esc Later"
            }
            Modal::BatchMove => {
                view.batch_move = Some(BatchMovePicker {
                    item_keys: vec![key()],
                    options: vec![Status::Ready, Status::Cancelled],
                    selected: 0,
                });
                "↑/↓ Choose  • ⏎ Move  • q/Esc Cancel"
            }
            Modal::MovePicker => {
                view.move_picker = Some(MovePicker {
                    item_key: key(),
                    from: Status::Backlog,
                    options: vec![Status::Ready, Status::Cancelled],
                    selected: 0,
                });
                "↑/↓ Choose  • ⏎ Move  • q/Esc Cancel"
            }
            Modal::Dependencies => {
                let other = |id: i64| crate::domain::Item {
                    id,
                    key: format!("S-{id}"),
                    title: "记录日志".to_string(),
                    ..view.items[0].clone()
                };
                let picker = DependencyPicker::new(&view.items[0], vec![other(8), other(9)]);
                view.dependency_picker = Some(picker);
                "Space Add / remove  • ↑/↓ Choose  • ⏎/Esc Close"
            }
            Modal::Machines => {
                let known = ["主机", "笔记本"].map(str::to_string).into();
                let current = ["主机".to_string()].into();
                view.machine_picker = Some(MachinePicker::new(vec![key()], known, current));
                "↑/↓ Choose  • ⏎ Assign  • Ctrl-E Edit  • Esc Cancel"
            }
            Modal::MachineForm => {
                view.machine_form = Some(MachineForm::new("主机", None, None));
                "Tab/⏎ Next field  • Shift-Tab Previous field  • Esc Cancel"
            }
            Modal::TakeBack => {
                view.take_back = Some(TakeBackDialog {
                    item_key: key(),
                    there: Some(TakeBack {
                        machine: "主机".to_string(),
                        branch: "工作/演示/7".to_string(),
                        ..TakeBack::sample(view.items[0].clone(), Presence::Online, false)
                    }),
                });
                "y Take back  • Ctrl-E Edit  • n/q/Esc No"
            }
            Modal::Away => {
                let item = view.items[0].clone();
                view.away = Some(AwayDialog {
                    plan: SendAway::sample("主机", item, dispatch_to("主机")),
                    scroll: Cell::default(),
                });
                "y Hand over  • k Keep them there  • n/q/Esc No"
            }
            Modal::Dropdown => {
                // Over the form that it belongs to.
                open(view, Modal::NewItem);
                let form = NewItemForm {
                    field: NewItemField::Kind,
                    ..NewItemForm::default()
                };
                view.dropdown = form.dropdown();
                "↑/↓ Choose  • ⏎ Select  • q/Esc Cancel"
            }
            Modal::StartForm => {
                view.start_form = Some(StartForm {
                    item_keys: vec![key()],
                    agent_kind: "claude".to_string(),
                    fallback: None,
                    dry_run: false,
                    field: StartField::Agent,
                    mode: StartMode::Start,
                    plan: Vec::new(),
                });
                "⏎ Open list  • Tab Next field  • Shift-Tab Previous field  • Esc Cancel"
            }
            Modal::LinkForm => {
                let some = |text: &str| Some(text.to_string());
                let link = [some("w1"), some("w1:t2"), some("w1:p1"), some("claude")];
                view.link_form = Some(LinkForm::new(key(), link));
                "Tab/⏎ Next field  • Shift-Tab Previous field  • Esc Cancel"
            }
            Modal::ReworkForm => {
                let form = ReworkForm::new(key(), String::new(), String::new(), Recipient::New);
                view.rework_form = Some(form);
                "⏎ Edit text  • Tab Next field  • Shift-Tab Previous field  • Esc Cancel"
            }
            Modal::PromptForm => {
                view.prompt_form = Some(PromptForm::new(key(), String::new()));
                "⏎ Send  • Esc Cancel"
            }
            Modal::NoteForm => {
                view.note_form = Some(NoteForm {
                    item_key: key(),
                    action: NoteAction::Block,
                    text: String::new(),
                });
                "⏎ Block  • Esc Cancel"
            }
            Modal::RenameForm => {
                view.rename_form = Some(RenameForm::new("演示"));
                "⏎ Save  • Esc Cancel"
            }
            Modal::NewItem => {
                view.new_item = Some(NewItemForm::default());
                "Tab/⏎ Next field  • Shift-Tab Previous field  • Esc Cancel"
            }
            Modal::SprintForm => {
                view.sprint_form = Some(SprintForm::new(14, SprintMode::StartNow));
                "Tab/⏎ Next field  • Shift-Tab Previous field  • Esc Cancel"
            }
            Modal::SprintEditForm => {
                view.sprint_edit_form = Some(SprintEditForm::new(&sprint));
                "Tab/⏎ Next field  • Shift-Tab Previous field  • Esc Cancel"
            }
            Modal::PendingCloseSprint => {
                view.pending_close_sprint = Some(CloseSprintPreview {
                    name: "第1期".to_string(),
                    done_points: 5,
                    done_count: 2,
                    carryover_count: 1,
                    elsewhere_count: 0,
                    archived_count: 1,
                    archived_points: 3,
                    goal: Some("上传可靠".to_string()),
                    goal_met: None,
                    goal_progress: GoalProgress::default(),
                });
                "y Close sprint  • g Change goal outcome  • n/q/Esc No"
            }
            Modal::SprintHistory => {
                let selected = SprintView::CurrentWork;
                view.sprint_history = Some(SprintHistory { selected });
                "↑/↓ Choose  • ⏎ View  • q/Esc Close"
            }
            Modal::Boards => {
                view.boards = vec![listed_board(1, "演示"), listed_board(2, "记账")];
                view.board_list = Some(BoardList { selected: 1 });
                "↑/↓ Choose  • ⏎ Switch  • q/Esc Close"
            }
            Modal::Push => {
                let plan = PushPlan::sample("/远程/演示", unpushed(3));
                let shows = PushShows::Plan(Box::new(plan));
                view.push_dialog = Some(PushDialog::new(shows));
                "y Push  • ⏎ Cancel  • Tab Other button  • n/q/Esc Cancel"
            }
            Modal::EventPrompt => {
                view.event_prompt = Some(SprintEventPrompt {
                    sprint,
                    event: ScrumEvent::SprintReview,
                    wrote: None,
                });
                "y/⏎ Sprint Review  • s Skip to Retrospective  • n/q/Esc Later"
            }
            Modal::Deleted => {
                view.is_deleted = true;
                view.boards = vec![listed_board(2, "记账")];
                "o/⏎ Other boards  • q/Esc Quit"
            }
        }
    }

    /// So many items that are merged and not pushed, with two commits each.
    pub(in crate::tui::ui) fn unpushed(items: usize) -> Unpushed {
        let item = |id| MergedItem {
            id,
            key: format!("S-{id}"),
            title: "上传可靠".to_string(),
            status: Status::Done,
        };
        Unpushed {
            commits: 2 * items,
            items: (1..=items as i64).map(item).collect(),
        }
    }

    /// The board with an item selected.
    fn board() -> BoardView {
        BoardView {
            selected_col: 1,
            ..sample_view()
        }
    }

    pub(in crate::tui::ui) fn opened(modal: Modal) -> BoardView {
        let mut view = board();
        open(&mut view, modal);
        view
    }

    /// The rows above the footer, and the footer.
    fn screen(view: &BoardView, width: u16, height: u16) -> (String, String) {
        let cells = screen_cells(width, height, |frame| draw(frame, view));
        let mut rows: Vec<String> = cells.iter().map(|row| row.concat()).collect();
        let footer = rows.pop().expect("a last row").trim_end().to_string();
        (rows.join("\n"), footer)
    }

    fn footer(view: &BoardView) -> String {
        screen(view, 80, 24).1
    }

    #[test]
    fn the_footer_has_the_keys_of_the_overlay_on_top() {
        for (index, modal) in MODALS.into_iter().enumerate() {
            assert_eq!(modal as usize, index, "{modal:?}");
            let mut view = board();
            let keys = footer(&view);
            assert!(keys.starts_with("s Start  • "), "{keys}");
            assert!(keys.ends_with("⋯ More  • ? Help"), "{keys}");

            let expected = open(&mut view, modal);
            assert_eq!(view.active_modal(), Some(modal));
            assert_eq!(footer(&view), expected, "{modal:?}");
        }
    }

    #[test]
    fn an_overlay_leaves_its_keys_to_the_footer() {
        for locale in [Locale::En, Locale::Zh] {
            TEST_LOCALE.set(Some(locale));
            for modal in MODALS {
                let view = opened(modal);
                let (hints, close) = modal_hints(&view, modal, true);
                for Hint { description, .. } in hints.iter().chain([&close]) {
                    let translated = tr(description) != *description;
                    assert_eq!(translated, locale == Locale::Zh, "{description}");
                }
                let close = format!("{} {}", close.keys, tr(close.description));
                // Down to the smallest windows that can show the overlay at all.
                for (width, height) in [(30, 12), (80, 10), (80, 24), (200, 60)] {
                    let place = format!("{modal:?} {width}x{height}");
                    let (above, footer) = screen(&view, width, height);
                    assert!(footer.ends_with(&close), "{place}: {footer}");
                    // These two list the keys.
                    if matches!(modal, Modal::Help | Modal::More) {
                        continue;
                    }
                    for key in ["Esc", "Enter", "⏎", "Ctrl", "Shift-", "↑", "[y]", "[n]"] {
                        assert!(!above.contains(key), "{place}, {key}:\n{above}");
                    }
                }
            }
        }
    }

    #[test]
    fn all_keys_fit_into_eighty_columns_but_for_the_least_useful_one() {
        for locale in [Locale::En, Locale::Zh] {
            TEST_LOCALE.set(Some(locale));
            for modal in MODALS {
                let mut view = opened(modal);
                if let Some(retro) = &mut view.retro {
                    let text = "ask earlier".to_string();
                    let selected = true;
                    retro.work.notes.actions = vec![ProposedAction { text, selected }];
                }
                let (mut hints, close) = modal_hints(&view, modal, true);
                hints.pop_if(|_| matches!(modal, Modal::Retro | Modal::ReworkForm));
                hints.push(close);
                let texts = hints
                    .iter()
                    .map(|hint| format!("{} {}", hint.keys, tr(hint.description)));
                let line = texts.collect::<Vec<_>>().join("  • ");
                let width = ratatui::text::Span::raw(&line).width();
                assert!(width <= 80, "{width}: {line}");
            }
        }
    }

    #[test]
    fn the_keys_follow_the_state_of_the_overlay() {
        let check = |modal: Modal, change: &dyn Fn(&mut BoardView), expected: &str| {
            let mut view = opened(modal);
            change(&mut view);
            assert_eq!(footer(&view), expected);
        };

        let fields = "Tab Next field  • Shift-Tab Previous field  • Esc Cancel";
        for (field, enter) in [
            (NewItemField::Description, "⏎ Edit text  • "),
            (NewItemField::Create, "⏎ Create item  • "),
        ] {
            let change = |view: &mut BoardView| view.new_item.as_mut().unwrap().field = field;
            check(Modal::NewItem, &change, &format!("{enter}{fields}"));
        }
        check(
            Modal::NewItem,
            &|view| view.new_item.as_mut().unwrap().field = NewItemField::Kind,
            "⏎ Open list  • ←/→ Change  • Tab Next field  • Esc Cancel",
        );
        for (field, enter) in [
            (StartField::DryRun, "⏎ Change  • "),
            (StartField::Start, "⏎ Start  • "),
        ] {
            let change = |view: &mut BoardView| view.start_form.as_mut().unwrap().field = field;
            check(Modal::StartForm, &change, &format!("{enter}{fields}"));
        }
        let only_waits = |view: &mut BoardView| {
            let form = view.start_form.as_mut().unwrap();
            form.field = StartField::Start;
            // The agent of S-3 is starting without this form.
            form.plan = vec![
                planned("S-1", queued_start(1, &["S-2"], 0)),
                kept("S-3", starting(3)),
            ];
        };
        let queues = format!("⏎ Put in the queue  • {fields}");
        check(Modal::StartForm, &only_waits, &queues);
        for (field, mode, enter) in [
            (SprintField::Mode, SprintMode::StartNow, "⏎/←/→ Change mode"),
            (SprintField::Start, SprintMode::StartNow, "⏎ Start sprint"),
            (SprintField::Start, SprintMode::PlanOnly, "⏎ Plan sprint"),
        ] {
            let change = |view: &mut BoardView| {
                let form = view.sprint_form.as_mut().unwrap();
                (form.field, form.mode) = (field, mode);
                form.proposed.1 = mode;
            };
            check(Modal::SprintForm, &change, &format!("{enter}  • {fields}"));
        }
        check(
            Modal::LinkForm,
            &|view| view.link_form.as_mut().unwrap().field = LinkField::Link,
            &format!("⏎ Link  • {fields}"),
        );
        check(
            Modal::SprintEditForm,
            &|view| view.sprint_edit_form.as_mut().unwrap().field = SprintEditField::Save,
            &format!("⏎ Save  • {fields}"),
        );
        check(
            Modal::ReworkForm,
            &|view| view.rework_form.as_mut().unwrap().field = ReworkField::Send,
            &format!("⏎ Return for rework  • {fields}"),
        );
        for (field, enter) in [
            (MachineField::Color, "⏎ Open list  • "),
            (MachineField::Save, "⏎ Save  • "),
            (MachineField::Cancel, "⏎ Cancel  • "),
        ] {
            let change = |view: &mut BoardView| view.machine_form.as_mut().unwrap().field = field;
            check(Modal::MachineForm, &change, &format!("{enter}{fields}"));
        }
        check(
            Modal::NoteForm,
            &|view| view.note_form.as_mut().unwrap().action = NoteAction::Unblock,
            "⏎ Unblock  • Esc Cancel",
        );
        check(
            Modal::EventPrompt,
            &|view| view.event_prompt.as_mut().unwrap().event = ScrumEvent::Retrospective,
            "y/⏎ Retrospective  • n/q/Esc Later",
        );

        check(
            Modal::Planner,
            &|view| view.planner.busy = true,
            "Ctrl-L Clear chat  • Esc Close",
        );
        check(
            Modal::PlannerPreview,
            &|view| {
                view.planner.input = "x".to_string();
                view.asks_to_discard = true;
            },
            "y/⏎ Create sprint  • n/q/Esc Back",
        );
        check(
            Modal::SprintReview,
            &|view| view.sprint_review.as_mut().unwrap().feedback_input = Some(String::new()),
            "⏎ Add  • Esc Cancel",
        );
        let existing = "y Overwrite  • k Keep, counts as held  • n/q/Esc Cancel";
        let path = || Some("docs/s1.md".to_string());
        check(
            Modal::SprintReview,
            &|view| view.sprint_review.as_mut().unwrap().existing = path(),
            existing,
        );
        check(
            Modal::Retro,
            &|view| view.retro.as_mut().unwrap().existing = path(),
            existing,
        );
        let change = |view: &mut BoardView| {
            let work = &mut view.retro.as_mut().unwrap().work;
            work.drafting = true;
            let text = "ask earlier".to_string();
            let selected = false;
            work.notes.actions = vec![ProposedAction { text, selected }];
        };
        let expected =
            "e Edit  • w Write  • Tab/Space Actions  • ↑/↓ Scroll  • r Refresh  • q/Esc Close";
        check(Modal::Retro, &change, expected);
        let unwritten = |view: &mut BoardView| {
            change(view);
            let work = &mut view.retro.as_mut().unwrap().work;
            (work.drafting, work.changed) = (false, true);
        };
        // The last three have no room in 80 columns. Two of them can be clicked, so there is a way.
        let expected = "e Edit  • w Write  • d Draft  • Tab/Space Actions  • ⋯ More  • q/Esc Close";
        check(Modal::Retro, &unwritten, expected);
        let asks = |view: &mut BoardView| {
            unwritten(view);
            view.retro.as_mut().unwrap().asks_to_discard_notes = true;
        };
        check(Modal::Retro, &asks, "y Discard notes  • n/q/Esc No");

        check(
            Modal::Dependencies,
            &|view| view.dependency_picker.as_mut().unwrap().filter = "x".to_string(),
            "Space Add / remove  • ↑/↓ Choose  • Ctrl-U Clear filter  • ⏎/Esc Close",
        );
        // Nothing can be chosen with a text that is no name.
        check(
            Modal::Machines,
            &|view| {
                let picker = view.machine_picker.as_mut().unwrap();
                picker.known.clear();
                picker.input = "Mini".to_string();
            },
            "Esc Esc Discard",
        );
        let with_hub = |view: &mut BoardView, away: Option<Away>| {
            let mut hub = HubLink::sample(Timestamp::now());
            hub.machines[0].away = away;
            view.hub = Some(hub);
        };
        let selected = |name: &'static str, away| {
            move |view: &mut BoardView| {
                with_hub(view, away);
                view.machine_picker.as_mut().unwrap().known = vec![name.to_string()];
            }
        };
        let away = Away {
            since: Timestamp::now(),
            keep: false,
        };
        let take_out = "↑/↓ Choose  • ⏎ Assign  • Ctrl-E Edit  • Ctrl-O Take it out  • Esc Cancel";
        check(Modal::Machines, &selected("air", None), take_out);
        let is_back = "↑/↓ Choose  • ⏎ Assign  • Ctrl-E Edit  • Ctrl-O It is back  • Esc Cancel";
        check(Modal::Machines, &selected("air", Some(away)), is_back);
        // This computer gives the items to the others.
        let here = "↑/↓ Choose  • ⏎ Assign  • Ctrl-E Edit  • Esc Cancel";
        check(Modal::Machines, &selected("mini", None), here);
        check(
            Modal::TakeBack,
            &|view| {
                with_hub(view, None);
                let there = view.take_back.as_mut().unwrap().there.as_mut().unwrap();
                there.machine = "air".to_string();
            },
            "y Take back  • Ctrl-E Edit  • Ctrl-O Take it out  • n/q/Esc No",
        );
        check(
            Modal::Away,
            &|view| view.away.as_mut().unwrap().plan.unfinished.clear(),
            "y Send away  • n/q/Esc No",
        );
        check(Modal::Deleted, &|view| view.boards.clear(), "q/Esc Quit");
        let push = |shows: PushShows, field| {
            move |view: &mut BoardView| {
                let dialog = view.push_dialog.as_mut().unwrap();
                (dialog.shows, dialog.field) = (shows.clone(), field);
            }
        };
        let plan = |items| {
            let plan = PushPlan::sample("/origin.git", unpushed(items));
            PushShows::Plan(Box::new(plan))
        };
        let failed = || PushShows::Failed {
            push: None,
            why: "no answer".to_string(),
            said: Said::default(),
        };
        for (shows, field, expected) in [
            (PushShows::Asking, PushField::Close, "q/Esc Close"),
            (plan(0), PushField::Close, "q/Esc Close"),
            (
                plan(1),
                PushField::Go,
                "y Push  • ⏎ Push  • Tab Other button  • n/q/Esc Cancel",
            ),
            (
                failed(),
                PushField::Close,
                "r Try again  • ⏎ Close  • Tab Other button  • q/Esc Close",
            ),
            (
                failed(),
                PushField::Go,
                "r Try again  • ⏎ Try again  • Tab Other button  • q/Esc Close",
            ),
        ] {
            check(Modal::Push, &push(shows, field), expected);
        }
        let round = |round: Round, confirms| {
            move |view: &mut BoardView| {
                let dialog = view.round_dialog.as_mut().unwrap();
                (dialog.round, dialog.confirms) = (round.clone(), confirms);
            }
        };
        let review = |state| Round::Review(finished_review(state));
        let merge = || Round::Merge(pending_finalize(1));
        let dispatch = |is_open| Round::Dispatch {
            dispatch: dispatch_to("mini"),
            is_open,
        };
        for (round, expected) in [
            (
                round(review(ReviewState::Pending), true),
                "y Cancel the review  • n/q/Esc No",
            ),
            (
                round(merge(), false),
                "c Cancel the merge  • f Focus  • q/Esc Close",
            ),
            (round(merge(), true), "y Cancel the merge  • n/q/Esc No"),
            (round(review(ReviewState::Approved), false), "q/Esc Close"),
            // There is no agent yet.
            (
                round(Round::Start(queued_start(1, &["S-2"], 0)), false),
                "c Leave the queue  • q/Esc Close",
            ),
            (
                round(Round::Start(starting(1)), false),
                "c Cancel the start  • q/Esc Close",
            ),
            (
                round(dispatch(true), false),
                "c Cancel the start  • q/Esc Close",
            ),
            (
                round(dispatch(true), true),
                "y Cancel the start  • n/q/Esc No",
            ),
            (round(dispatch(false), false), "q/Esc Close"),
        ] {
            check(Modal::Round, &round, expected);
        }

        // The keys of overlays that `[keys]` changes. Their own come first: `j` scrolls.
        for (modal, name, key, expected) in [
            (
                Modal::ItemDetail,
                "reload",
                "x",
                "e Edit  • x Refresh  • q/Esc Close",
            ),
            (Modal::ItemDetail, "reload", "j", "e Edit  • q/Esc Close"),
            (Modal::ItemDetail, "edit", "j", "r Refresh  • q/Esc Close"),
            (Modal::Help, "help", "x", "↑/↓ Scroll  • x/q/Esc Close"),
            (Modal::Help, "help", "j", "↑/↓ Scroll  • q/Esc Close"),
            (
                Modal::Deleted,
                "boards",
                "Z",
                "Z/⏎ Other boards  • q/Esc Quit",
            ),
            (
                Modal::Deleted,
                "boards",
                "j",
                "⏎ Other boards  • q/Esc Quit",
            ),
        ] {
            let keys = [(name.to_string(), key.to_string())];
            let bind = |view: &mut BoardView| {
                view.keymap = Keymap::from_config(&keys.clone().into());
            };
            check(modal, &bind, expected);
        }
    }

    /// What came of the last key took the place of the hints before.
    /// On the board of another Machine, nothing is offered that is refused there.
    #[test]
    fn a_joined_board_only_offers_what_can_be_looked_at() {
        for (modal, expected) in [
            (Modal::SprintReview, "r Refresh  • q/Esc Close"),
            (Modal::Retro, "↑/↓ Scroll  • r Refresh  • q/Esc Close"),
            (Modal::Standup, "r Refresh  • q/Esc Close"),
            (Modal::FollowUps, "↑/↓ Choose  • a Show all  • q/Esc Close"),
        ] {
            let mut view = opened(modal);
            let own = footer(&view);
            show_joined(&mut view, "mac");
            assert_eq!(footer(&view).trim(), expected, "{modal:?}");
            assert_ne!(footer(&view), own, "{modal:?}");
        }
    }

    #[test]
    fn a_message_in_an_overlay_leaves_the_keys_alone() {
        let message = || Some(StatusText::verbatim("wrote docs/s1.md"));
        for modal in [Modal::SprintReview, Modal::Retro, Modal::Standup] {
            let mut view = opened(modal);
            let before = footer(&view);
            view.sprint_review
                .iter_mut()
                .for_each(|it| it.message = message());
            view.retro.iter_mut().for_each(|it| it.message = message());
            view.standup
                .iter_mut()
                .for_each(|it| it.message = message());
            let (above, after) = screen(&view, 80, 24);
            assert!(above.contains("wrote docs/s1.md"), "{above}");
            assert_eq!(after, before);
        }
    }

    #[test]
    fn scrolling_is_offered_when_there_is_more_to_see() {
        for modal in MODALS {
            let view = opened(modal);
            let (hints, _) = modal_hints(&view, modal, true);
            if !hints.iter().any(|hint| hint.description == SCROLL.1) {
                continue;
            }
            let offered = |height| screen(&view, 80, height).1.contains("↑/↓ Scroll");
            // The reason for a Rework is still empty.
            assert_eq!(offered(10), modal != Modal::ReworkForm, "{modal:?}");
            assert!(!offered(160), "{modal:?}");
        }
    }

    #[test]
    fn the_link_form_shows_all_its_fields() {
        let (above, _) = screen(&opened(Modal::LinkForm), 80, 24);
        for value in ["w1_", "w1:t2", "w1:p1", "claude", "[ Link ]"] {
            assert!(above.contains(value), "{value}:\n{above}");
        }
    }

    fn app_opened(modal: Modal) -> App {
        let mut app = test_app();
        let mut view = board();
        open(&mut view, modal);
        app.view = view;
        app
    }

    fn press(app: &mut App, code: KeyCode) {
        app.handle_key(code, KeyModifiers::NONE);
    }

    /// What the key of `[keys] quit`, `q` by default, has to do in `modal`.
    #[derive(Debug, Clone, Copy, PartialEq, Eq)]
    enum QOnModal {
        /// It goes into the text input that has the focus.
        Types,
        /// The form has no text field on focus: it stays open and unchanged.
        StaysInForm,
        /// It closes the overlay or cancels the selector.
        Closes,
        /// It answers a confirmation with no, and does nothing else.
        Declines,
        /// It quits the window, as Esc does, because the board is gone.
        Quits,
    }

    fn q_on_modal(modal: Modal) -> QOnModal {
        use QOnModal::*;
        match modal {
            Modal::TextBox
            | Modal::Planner
            | Modal::Dependencies
            | Modal::Machines
            | Modal::LinkForm
            | Modal::ReworkForm
            | Modal::PromptForm
            | Modal::NoteForm
            | Modal::RenameForm
            | Modal::NewItem
            | Modal::MachineForm
            | Modal::SprintEditForm => Types,
            Modal::StartForm | Modal::SprintForm => StaysInForm,
            Modal::ClickQuestion
            | Modal::PlannerPreview
            | Modal::PendingDone
            | Modal::PendingArchive
            | Modal::PendingUnplan
            | Modal::PendingUnlink
            | Modal::Away
            | Modal::TakeBack
            | Modal::PendingCloseSprint
            | Modal::Push
            | Modal::EventPrompt => Declines,
            Modal::Deleted => Quits,
            Modal::More
            | Modal::Help
            | Modal::Burndown
            | Modal::Cfd
            | Modal::Flow
            | Modal::Swimlane
            | Modal::SprintReview
            | Modal::Retro
            | Modal::FollowUps
            | Modal::Standup
            | Modal::ItemDetail
            | Modal::Round
            | Modal::PromptPreview
            | Modal::EditConflict
            | Modal::BatchMove
            | Modal::MovePicker
            | Modal::Dropdown
            | Modal::SprintHistory
            | Modal::Boards => Closes,
        }
    }

    fn got_q(app: &App, modal: Modal) -> bool {
        let view = &app.view;
        match modal {
            Modal::TextBox => view
                .text_box
                .as_ref()
                .is_some_and(|text_box| text_box.text().ends_with('q')),
            Modal::Planner => view.planner.input.ends_with('q'),
            Modal::Dependencies => view
                .dependency_picker
                .as_ref()
                .is_some_and(|picker| picker.filter == "q"),
            Modal::Machines => view
                .machine_picker
                .as_ref()
                .is_some_and(|picker| picker.input == "q"),
            Modal::LinkForm => view
                .link_form
                .as_ref()
                .is_some_and(|form| form.workspace.ends_with('q')),
            Modal::ReworkForm => view
                .rework_form
                .as_ref()
                .is_some_and(|form| form.text == "q"),
            Modal::PromptForm => view
                .prompt_form
                .as_ref()
                .is_some_and(|form| form.text == "q"),
            Modal::NoteForm => view.note_form.as_ref().is_some_and(|form| form.text == "q"),
            Modal::RenameForm => view
                .rename_form
                .as_ref()
                .is_some_and(|form| form.text.ends_with('q')),
            Modal::NewItem => view.new_item.as_ref().is_some_and(|form| form.title == "q"),
            Modal::MachineForm => view
                .machine_form
                .as_ref()
                .is_some_and(|form| form.alias == "q"),
            Modal::SprintEditForm => view
                .sprint_edit_form
                .as_ref()
                .is_some_and(|form| form.name.ends_with('q')),
            _ => panic!("not a text modal: {modal:?}"),
        }
    }

    fn assert_closed(app: &App, modal: Modal) {
        assert_ne!(app.view.active_modal(), Some(modal), "{modal:?}");
        match modal {
            Modal::More => assert!(app.view.more.is_none()),
            Modal::Help => assert!(!app.view.help_open),
            Modal::Burndown => assert!(app.view.burndown.is_none()),
            Modal::Cfd => assert!(app.view.cfd.is_none()),
            Modal::Flow => assert!(app.view.flow.is_none()),
            Modal::Swimlane => assert!(app.view.swimlane.is_none()),
            Modal::SprintReview => assert!(app.view.sprint_review.is_none()),
            Modal::Retro => assert!(app.view.retro.is_none()),
            Modal::FollowUps => assert!(app.view.follow_up_list.is_none()),
            Modal::Standup => assert!(app.view.standup.is_none()),
            Modal::ItemDetail => assert!(app.view.item_detail.is_none()),
            Modal::Round => assert!(app.view.round_dialog.is_none()),
            Modal::PromptPreview => assert!(app.view.prompt_preview.is_none()),
            Modal::EditConflict => assert!(app.view.conflict.is_none()),
            Modal::BatchMove => {
                assert!(app.view.batch_move.is_none());
                assert_eq!(app.view.status, "batch move cancelled");
            }
            Modal::MovePicker => {
                assert!(app.view.move_picker.is_none());
                assert_eq!(app.view.status, "move cancelled");
            }
            Modal::Dropdown => {
                assert!(app.view.dropdown.is_none());
                let form = app.view.new_item.as_ref().expect("form stays");
                assert_eq!(form.title, "", "form unchanged");
            }
            Modal::SprintHistory => assert!(app.view.sprint_history.is_none()),
            Modal::Boards => assert!(app.view.board_list.is_none()),
            _ => panic!("not a closing modal: {modal:?}"),
        }
    }

    fn assert_declined(app: &App, modal: Modal) {
        assert!(!app.should_quit, "{modal:?}");
        assert_ne!(app.view.active_modal(), Some(modal), "{modal:?}");
        match modal {
            Modal::ClickQuestion => {
                assert!(app.view.click_question.is_none());
                assert!(app.view.items[0].archived_at.is_none());
            }
            Modal::PlannerPreview => {
                assert!(app.view.planner_preview.is_none());
                assert!(app.view.planner_open);
                assert!(
                    app.store
                        .list_sprints(app.board.id)
                        .expect("sprints")
                        .is_empty()
                );
            }
            Modal::PendingDone => {
                assert!(app.view.pending_done.is_none());
                assert_eq!(app.view.status, "done cancelled");
                assert!(app.view.pending.is_empty());
            }
            Modal::PendingArchive => {
                assert!(app.view.pending_archive.is_none());
                assert_eq!(app.view.status, "archive cancelled · marks kept");
                assert!(app.view.items[0].archived_at.is_none());
            }
            Modal::PendingUnplan => {
                assert!(app.view.pending_unplan.is_none());
                assert_eq!(
                    app.view.status,
                    "return to the backlog cancelled · marks kept"
                );
            }
            Modal::PendingUnlink => {
                assert!(app.view.pending_unlink.is_none());
                assert_eq!(app.view.status, "unlink cancelled");
            }
            Modal::Away => assert!(app.view.away.is_none()),
            Modal::TakeBack => {
                assert!(app.view.take_back.is_none());
                assert_eq!(app.view.status, "S-1 stays where it is");
            }
            Modal::PendingCloseSprint => {
                assert!(app.view.pending_close_sprint.is_none());
                assert_eq!(app.view.status, "close sprint cancelled");
            }
            Modal::Push => {
                assert!(app.view.push_dialog.is_none());
                assert_eq!(app.view.status, "nothing was pushed");
            }
            Modal::EventPrompt => {
                assert!(app.view.event_prompt.is_none());
                assert!(app.view.sprint_review.is_none());
                assert!(app.view.retro.is_none());
                assert!(app.view.status.contains("later: I opens the Sprint Review"));
            }
            _ => panic!("not a declining modal: {modal:?}"),
        }
    }

    /// Every `Modal` is listed here through `q_on_modal`, so a new one has to say what q does.
    #[test]
    fn q_does_what_the_kind_of_overlay_says() {
        for modal in MODALS {
            let mut app = app_opened(modal);
            let items = format!("{:?}", app.view.items);
            let pending = format!("{:?}", app.view.pending);
            press(&mut app, KeyCode::Char('q'));
            match q_on_modal(modal) {
                QOnModal::Types => {
                    assert!(!app.should_quit, "{modal:?}");
                    assert_eq!(app.view.active_modal(), Some(modal), "{modal:?}");
                    assert!(got_q(&app, modal), "{modal:?}");
                    assert!(!app.view.asks_to_discard, "{modal:?}");
                }
                QOnModal::StaysInForm => {
                    assert!(!app.should_quit, "{modal:?}");
                    assert_eq!(app.view.active_modal(), Some(modal), "{modal:?}");
                    assert!(!app.view.asks_to_discard, "{modal:?}");
                    match modal {
                        Modal::StartForm => {
                            let form = app.view.start_form.as_ref().expect("form");
                            assert_eq!(form.agent_kind, "claude");
                            assert_eq!(form.field, StartField::Agent);
                            assert!(!form.dry_run);
                        }
                        Modal::SprintForm => {
                            let form = app.view.sprint_form.as_ref().expect("form");
                            assert_eq!(form.days, "14");
                            assert_eq!(form.field, SprintField::Days);
                        }
                        _ => unreachable!(),
                    }
                }
                QOnModal::Closes => {
                    assert!(!app.should_quit, "{modal:?}");
                    assert_closed(&app, modal);
                }
                QOnModal::Declines => {
                    assert_declined(&app, modal);
                    assert_eq!(format!("{:?}", app.view.items), items, "{modal:?}");
                    assert_eq!(format!("{:?}", app.view.pending), pending, "{modal:?}");
                }
                QOnModal::Quits => assert!(app.should_quit, "{modal:?}"),
            }
        }
    }

    #[test]
    fn q_is_no_in_the_states_of_a_modal_that_ask_a_question() {
        // A confirmation inside the round dialog: q backs out of the question, not the round.
        let mut app = app_opened(Modal::Round);
        app.view.round_dialog.as_mut().expect("dialog").confirms = true;
        app.reload_requested = false;
        press(&mut app, KeyCode::Char('q'));
        let dialog = app.view.round_dialog.as_ref().expect("dialog stays");
        assert!(!dialog.confirms);
        assert!(!app.should_quit && !app.reload_requested);
        press(&mut app, KeyCode::Char('q'));
        assert!(app.view.round_dialog.is_none());
        assert!(!app.should_quit && !app.reload_requested);

        // A document that exists already: q is neither overwrite nor keep.
        for modal in [Modal::SprintReview, Modal::Retro] {
            let mut app = app_opened(modal);
            let existing = Some("docs/s1.md".to_string());
            if modal == Modal::SprintReview {
                app.view.sprint_review.as_mut().expect("view").existing = existing;
            } else {
                app.view.retro.as_mut().expect("view").existing = existing;
            }
            press(&mut app, KeyCode::Char('q'));
            assert!(!app.should_quit, "{modal:?}");
            assert!(!app.reload_requested, "{modal:?}");
            assert_eq!(app.view.status, "", "{modal:?}");
            match modal {
                Modal::SprintReview => {
                    let view = app.view.sprint_review.as_ref().expect("stays open");
                    assert!(view.existing.is_none());
                    assert!(view.review.feedback.is_empty());
                }
                Modal::Retro => {
                    let view = app.view.retro.as_ref().expect("stays open");
                    assert!(view.existing.is_none());
                    assert!(view.message.is_none());
                }
                _ => unreachable!(),
            }
        }

        // A take-back question whose item is not there any more just closes.
        let mut app = app_opened(Modal::TakeBack);
        app.view.take_back.as_mut().expect("dialog").there = None;
        press(&mut app, KeyCode::Char('q'));
        assert!(app.view.take_back.is_none());
        assert!(!app.should_quit);
    }

    #[test]
    fn q_is_a_letter_in_every_text_input_and_esc_still_reminds_once() {
        // The feedback of the Sprint Review has a text input of its own.
        let mut app = app_opened(Modal::SprintReview);
        app.view
            .sprint_review
            .as_mut()
            .expect("view")
            .feedback_input = Some("ab".to_string());
        press(&mut app, KeyCode::Char('q'));
        let view = app.view.sprint_review.as_ref().expect("stays open");
        assert_eq!(view.feedback_input.as_deref(), Some("abq"));
        assert!(!app.view.asks_to_discard && !app.should_quit);
        press(&mut app, KeyCode::Esc);
        let view = app.view.sprint_review.as_ref().expect("asks first");
        assert_eq!(view.feedback_input.as_deref(), Some("abq"));
        assert!(app.view.asks_to_discard);
        press(&mut app, KeyCode::Char('q'));
        let view = app.view.sprint_review.as_ref().expect("stays open");
        assert_eq!(view.feedback_input.as_deref(), Some("abqq"));
        assert!(!app.view.asks_to_discard);

        // The planner keeps an unsent message just the same.
        let mut app = app_opened(Modal::Planner);
        app.view.planner.input = "ab".to_string();
        press(&mut app, KeyCode::Char('q'));
        assert_eq!(app.view.planner.input, "abq");
        assert!(!app.view.asks_to_discard && !app.should_quit);
        press(&mut app, KeyCode::Esc);
        assert_eq!(app.view.planner.input, "abq");
        assert!(app.view.asks_to_discard);
        press(&mut app, KeyCode::Char('q'));
        assert_eq!(app.view.planner.input, "abqq");
        assert!(!app.view.asks_to_discard);
        assert!(app.view.planner_open);
    }

    #[test]
    fn q_does_not_close_a_form_whichever_field_has_the_focus() {
        // New item: a field that takes no text, and the button.
        let mut app = app_opened(Modal::NewItem);
        {
            let form = app.view.new_item.as_mut().expect("form");
            form.title = "kept".to_string();
            form.field = NewItemField::Kind;
        }
        press(&mut app, KeyCode::Char('q'));
        let form = app.view.new_item.as_ref().expect("stays open");
        assert_eq!(form.title, "kept");
        assert_eq!(form.field, NewItemField::Kind);
        assert!(!app.should_quit && !app.view.asks_to_discard);
        app.view.new_item.as_mut().expect("form").field = NewItemField::Create;
        press(&mut app, KeyCode::Char('q'));
        assert_eq!(app.view.active_modal(), Some(Modal::NewItem));
        assert_eq!(app.view.new_item.as_ref().expect("form").title, "kept");

        // Sprint form: the mode is a switch, the goal takes text.
        let mut app = app_opened(Modal::SprintForm);
        {
            let form = app.view.sprint_form.as_mut().expect("form");
            form.field = SprintField::Mode;
        }
        press(&mut app, KeyCode::Char('q'));
        let form = app.view.sprint_form.as_ref().expect("stays open");
        assert_eq!(form.field, SprintField::Mode);
        assert_eq!(form.mode, SprintMode::StartNow);
        app.view.sprint_form.as_mut().expect("form").field = SprintField::Goal;
        press(&mut app, KeyCode::Char('q'));
        let form = app.view.sprint_form.as_ref().expect("stays open");
        assert_eq!(form.goal, "q");

        // The buttons and switches of the other forms.
        let mut app = app_opened(Modal::LinkForm);
        app.view.link_form.as_mut().expect("form").field = LinkField::Link;
        let before = format!("{:?}", app.view.link_form);
        press(&mut app, KeyCode::Char('q'));
        assert_eq!(app.view.active_modal(), Some(Modal::LinkForm));
        assert!(!app.should_quit && !app.view.asks_to_discard);
        assert_eq!(format!("{:?}", app.view.link_form), before);

        let mut app = app_opened(Modal::ReworkForm);
        {
            let form = app.view.rework_form.as_mut().expect("form");
            form.text = "ab".to_string();
            form.field = ReworkField::Send;
        }
        press(&mut app, KeyCode::Char('q'));
        let form = app.view.rework_form.as_ref().expect("form");
        assert_eq!(form.text, "ab");
        assert_eq!(form.field, ReworkField::Send);
        assert!(!app.should_quit && !app.view.asks_to_discard);

        let mut app = app_opened(Modal::SprintEditForm);
        app.view.sprint_edit_form.as_mut().expect("form").field = SprintEditField::Save;
        let before = format!("{:?}", app.view.sprint_edit_form);
        press(&mut app, KeyCode::Char('q'));
        assert_eq!(app.view.active_modal(), Some(Modal::SprintEditForm));
        assert!(!app.should_quit && !app.view.asks_to_discard);
        assert_eq!(format!("{:?}", app.view.sprint_edit_form), before);

        // Start form has no text at all.
        let mut app = app_opened(Modal::StartForm);
        app.view.start_form.as_mut().expect("form").field = StartField::Start;
        press(&mut app, KeyCode::Char('q'));
        assert_eq!(app.view.active_modal(), Some(Modal::StartForm));
        assert!(!app.should_quit && !app.view.asks_to_discard);

        // A dropdown over a form is a list of its own: q cancels the list, not the form.
        let mut app = app_opened(Modal::Dropdown);
        app.view.new_item.as_mut().expect("form").title = "kept".to_string();
        press(&mut app, KeyCode::Char('q'));
        assert!(app.view.dropdown.is_none());
        assert_eq!(app.view.active_modal(), Some(Modal::NewItem));
        assert_eq!(app.view.new_item.as_ref().expect("form").title, "kept");
    }

    #[test]
    fn the_hints_name_the_key_of_quit_and_leave_it_out_where_the_keyboard_types() {
        for (modal, expected) in [
            (Modal::PendingDone, "y Accept  • n/x/Esc No"),
            (
                Modal::Round,
                "c Cancel the review  • f Focus  • x/Esc Close",
            ),
            (Modal::Help, "↑/↓ Scroll  • ?/x/Esc Close"),
            (Modal::Burndown, "x/Esc Close"),
            (Modal::ItemDetail, "e Edit  • r Refresh  • x/Esc Close"),
            (Modal::Deleted, "o/⏎ Other boards  • x/Esc Quit"),
            (
                Modal::NewItem,
                "Tab/⏎ Next field  • Shift-Tab Previous field  • Esc Cancel",
            ),
            (
                Modal::Dependencies,
                "Space Add / remove  • ↑/↓ Choose  • ⏎/Esc Close",
            ),
            (
                Modal::Machines,
                "↑/↓ Choose  • ⏎ Assign  • Ctrl-E Edit  • Esc Cancel",
            ),
        ] {
            let mut view = opened(modal);
            let keys = [("quit".to_string(), "x".to_string())];
            view.keymap = Keymap::from_config(&keys.into());
            assert_eq!(footer(&view), expected, "{modal:?}");
        }

        // An action bound to q still works in an overlay where q used to close it.
        let mut view = opened(Modal::ItemDetail);
        let keys = [
            ("quit".to_string(), "x".to_string()),
            ("reload".to_string(), "q".to_string()),
        ];
        view.keymap = Keymap::from_config(&keys.into());
        assert_eq!(footer(&view), "e Edit  • q Refresh  • x/Esc Close");

        // Without a key for quit, Esc is the only way back.
        let mut view = opened(Modal::PendingDone);
        let keys = [("quit".to_string(), "\t".to_string())];
        view.keymap = Keymap::from_config(&keys.into());
        assert_eq!(footer(&view), "y Accept  • n/Esc No");
    }

    #[test]
    fn the_close_and_no_hints_are_in_chinese_too() {
        TEST_LOCALE.set(Some(Locale::Zh));
        assert_eq!(footer(&opened(Modal::PendingDone)), "y 接受  • n/q/Esc 否");
        assert_eq!(
            footer(&opened(Modal::ItemDetail)),
            "e 编辑  • r 刷新  • q/Esc 关闭"
        );
        assert_eq!(
            footer(&opened(Modal::MovePicker)),
            "↑/↓ 选择  • ⏎ 移动  • q/Esc 取消"
        );
    }
}
