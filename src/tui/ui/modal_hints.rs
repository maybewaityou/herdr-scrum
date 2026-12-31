//! What the keys do while an overlay is open. The footer is the only place that
//! shows them, so an overlay does not name them again.

use super::help::{Hint, overlay_key};
use crate::domain::ScrumEvent;
use crate::service::Round;
use crate::service::away::SendAway;
use crate::tui::app::{
    BoardView, KeyAction, LinkField, MachinePicker, Modal, NewItemField, NoteAction, ReworkField,
    SprintEditField, SprintField, SprintMode, StartField, TakeBackDialog,
};

type Key<'a> = (&'a str, &'static str);

const SCROLL: Key = ("↑/↓", "Scroll");
const CHOOSE: Key = ("↑/↓", "Choose");
const CLOSE: Key = ("Esc", "Close");
const CANCEL: Key = ("Esc", "Cancel");
/// Something was entered in the form, so the first Esc only asks.
const DISCARD: Key = ("Esc Esc", "Discard");
/// It has asked.
const DISCARD_NOW: Key = ("Esc", "Discard");
/// In a question that `y` answers.
const NO: Key = ("n/Esc", "Cancel");

/// The keys of `modal` in its present state, the most useful first, and the one
/// that closes it or goes one step back. `scrolls` says whether it has more text
/// than it can show.
pub(super) fn modal_hints(view: &BoardView, modal: Modal, scrolls: bool) -> (Vec<Hint>, Hint) {
    let is_joined = view.joined.is_some();
    let reload = overlay_key(&view.keymap, KeyAction::Reload);
    let help = overlay_key(&view.keymap, KeyAction::Help);
    let close_help = help.map_or("Esc".to_string(), |key| format!("{key}/Esc"));
    let boards = overlay_key(&view.keymap, KeyAction::Boards);
    let other_boards = boards.map_or("⏎".to_string(), |key| format!("{key}/⏎"));
    let (keys, close): (Vec<Key>, Key) = match modal {
        Modal::PlannerPreview => (vec![("y/⏎", "Create sprint"), SCROLL], ("n/Esc", "Back")),
        Modal::Planner => {
            let mut keys = vec![("Ctrl-L", "Clear chat"), SCROLL];
            if !view.planner.busy {
                keys.splice(0..0, [("⏎", "Send"), ("Ctrl-G", "Generate plan")]);
            }
            (keys, CLOSE)
        }
        Modal::Help => (vec![SCROLL], (&close_help, "Close")),
        Modal::Burndown | Modal::Cfd => (Vec::new(), CLOSE),
        Modal::Swimlane => (vec![("g", "Change grouping")], CLOSE),
        Modal::SprintReview => sprint_review_keys(view),
        Modal::Retro => retro_keys(view),
        Modal::FollowUps => follow_up_keys(view),
        Modal::Standup => {
            let write = (!is_joined).then_some(("w", "Write Markdown"));
            let keys = write.into_iter().chain([SCROLL, ("r", "Refresh")]);
            (keys.collect(), CLOSE)
        }
        Modal::ItemDetail => {
            let refresh = reload.as_deref().map(|key| (key, "Refresh"));
            ([SCROLL].into_iter().chain(refresh).collect(), CLOSE)
        }
        Modal::PendingDone => (vec![("y", "Accept"), SCROLL], NO),
        Modal::Round => round_keys(view),
        Modal::PendingArchive => (vec![("y", "Archive")], NO),
        Modal::PendingUnplan => (vec![("y", "To backlog")], NO),
        Modal::PromptPreview => (vec![SCROLL], CLOSE),
        Modal::PendingUnlink => (vec![("y", "Unlink")], NO),
        Modal::BatchMove | Modal::MovePicker => (vec![CHOOSE, ("⏎", "Move")], CANCEL),
        Modal::Dependencies => {
            let mut keys = vec![("Space", "Add / remove"), CHOOSE];
            let picker = view.dependency_picker.as_ref();
            if picker.is_some_and(|picker| !picker.filter.is_empty()) {
                keys.push(("Ctrl-U", "Clear filter"));
            }
            (keys, ("⏎/Esc", "Close"))
        }
        Modal::Machines => {
            let choices = view.machine_picker.as_ref().map(MachinePicker::choices);
            let has_choices = choices.is_some_and(|choices| !choices.is_empty());
            let assign = has_choices.then_some([CHOOSE, ("⏎", "Assign")]);
            let selected = view.machine_picker.as_ref().and_then(MachinePicker::known);
            let away = selected.and_then(|name| away_key(view, name));
            (assign.into_iter().flatten().chain(away).collect(), CANCEL)
        }
        Modal::TakeBack => match &view.take_back {
            Some(TakeBackDialog {
                there: Some(there), ..
            }) => {
                let away = away_key(view, &there.machine);
                ([("y", "Take back")].into_iter().chain(away).collect(), NO)
            }
            _ => (Vec::new(), CLOSE),
        },
        Modal::Away => {
            let plan = view.away.as_ref().map(|dialog| &dialog.plan);
            let keys = if plan.is_some_and(SendAway::hands_over) {
                vec![("y", "Hand over"), ("k", "Keep them there"), SCROLL]
            } else {
                vec![("y", "Send away"), SCROLL]
            };
            (keys, NO)
        }
        Modal::Dropdown => (vec![CHOOSE, ("⏎", "Select")], CANCEL),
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
                ReworkField::Reason => "Edit in $EDITOR",
                ReworkField::Send => "Return for rework",
            });
            let mut keys = form_keys(enter);
            keys.push(SCROLL);
            (keys, CANCEL)
        }
        Modal::PromptForm => (vec![("⏎", "Send")], CANCEL),
        Modal::NoteForm => {
            let blocks = view.note_form.as_ref().map(|form| form.action) == Some(NoteAction::Block);
            let enter = if blocks { "Block" } else { "Unblock" };
            (vec![("⏎", enter)], CANCEL)
        }
        Modal::RenameForm => (vec![("⏎", "Save")], CANCEL),
        Modal::NewItem => {
            let keys = match view.new_item.as_ref().map(|form| form.field) {
                Some(field) if field.is_select() => {
                    let mut keys = form_keys(Some("Open list"));
                    keys.insert(1, ("←/→", "Change"));
                    keys
                }
                Some(field) if field.is_long_text() => form_keys(Some("Edit in $EDITOR")),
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
            vec![("y", "Close sprint"), ("g", "Change goal outcome")],
            NO,
        ),
        Modal::SprintHistory => (vec![CHOOSE, ("⏎", "View")], CLOSE),
        Modal::Boards => (vec![CHOOSE, ("⏎", "Switch")], CLOSE),
        Modal::EventPrompt => {
            let event = view.event_prompt.as_ref().map(|prompt| prompt.event);
            let keys = if event == Some(ScrumEvent::SprintReview) {
                vec![("y/⏎", "Sprint Review"), ("s", "Skip to Retrospective")]
            } else {
                vec![("y/⏎", "Retrospective")]
            };
            (keys, ("n/Esc", "Later"))
        }
        Modal::Deleted => {
            let has_others = !view.boards.is_empty();
            let keys = has_others.then_some((other_boards.as_str(), "Other boards"));
            (keys.into_iter().collect(), ("q/Esc", "Quit"))
        }
    };
    // Without an input on top, Esc does the same as always, even if a plan has arrived
    // and covers the question.
    let close = match (view.has_unsaved_input(), view.asks_to_discard) {
        (false, _) => close,
        (true, false) => DISCARD,
        (true, true) => DISCARD_NOW,
    };
    let hint = |(key, description): Key| (key.to_string(), description);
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
    Some(("Ctrl-O", does))
}

/// The keys to go through a form. `enter` is what Enter does in the present field,
/// unless it only goes on to the next one.
fn form_keys(enter: Option<&'static str>) -> Vec<Key<'static>> {
    let previous = ("Shift-Tab", "Previous field");
    match enter {
        Some(enter) => vec![("⏎", enter), ("Tab", "Next field"), previous],
        None => vec![("Tab/⏎", "Next field"), previous],
    }
}

fn round_keys(view: &BoardView) -> (Vec<Key<'static>>, Key<'static>) {
    let dialog = view.round_dialog.as_ref();
    let Some(dialog) = dialog.filter(|dialog| dialog.round.is_open()) else {
        return (Vec::new(), CLOSE);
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
        return (vec![("y", cancel)], ("n/Esc", "Back"));
    }
    let mut keys = vec![("c", cancel)];
    // There may be nobody to go to yet.
    if dialog.round.has_agent() {
        keys.push(("f", "Focus"));
    }
    (keys, CLOSE)
}

/// While the human decides about a document that exists already.
fn existing_document_keys() -> (Vec<Key<'static>>, Key<'static>) {
    let keys = vec![("y", "Overwrite"), ("k", "Keep, counts as held")];
    (keys, NO)
}

fn sprint_review_keys(view: &BoardView) -> (Vec<Key<'static>>, Key<'static>) {
    let review = view.sprint_review.as_ref();
    if review.is_some_and(|review| review.feedback_input.is_some()) {
        return (vec![("⏎", "Add")], CANCEL);
    }
    if review.is_some_and(|review| review.existing.is_some()) {
        return existing_document_keys();
    }
    if view.joined.is_some() {
        return (vec![SCROLL, ("r", "Refresh")], CLOSE);
    }
    let keys = vec![
        ("a", "Add feedback"),
        ("w", "Write docs/review"),
        SCROLL,
        ("r", "Refresh"),
    ];
    (keys, CLOSE)
}

fn retro_keys(view: &BoardView) -> (Vec<Key<'static>>, Key<'static>) {
    let retro = view.retro.as_ref();
    if retro.is_some_and(|retro| retro.existing.is_some()) {
        return existing_document_keys();
    }
    if view.joined.is_some() {
        return (vec![SCROLL, ("r", "Refresh")], CLOSE);
    }
    let mut keys = Vec::new();
    if !retro.is_some_and(|retro| retro.work.drafting) {
        keys.push(("d", "Draft"));
    }
    keys.push(("e", "Edit"));
    if retro.is_some_and(|retro| !retro.work.notes.actions.is_empty()) {
        keys.push(("Tab/Space", "Actions"));
    }
    keys.extend([("w", "Write"), SCROLL, ("r", "Refresh")]);
    (keys, CLOSE)
}

fn follow_up_keys(view: &BoardView) -> (Vec<Key<'static>>, Key<'static>) {
    let mut keys = Vec::new();
    if view.selected_follow_up().is_some() {
        keys = vec![("n", "New item from it"), ("x", "Dismiss"), CHOOSE];
        if view.joined.is_some() {
            keys = vec![CHOOSE];
        }
    }
    let all = view.follow_up_list.as_ref().is_some_and(|list| list.all);
    let show = if all { "Open only" } else { "Show all" };
    keys.push(("a", show));
    (keys, CLOSE)
}

#[cfg(test)]
pub(super) mod tests {
    use super::*;

    use std::cell::Cell;

    use jiff::Timestamp;

    use crate::domain::{
        Away, CfdPoint, GoalProgress, HubLink, ItemReview, Presence, ReviewState, Sprint,
        SprintSnapshot, Status,
    };
    use crate::service::Recipient;
    use crate::service::away::SendAway;
    use crate::service::increment::SprintReview;
    use crate::service::retro::ProposedAction;
    use crate::service::take_back::TakeBack;
    use crate::service::{ScopeChange, StandupReport};
    use crate::tui::app::{
        AwayDialog, BatchMovePicker, BoardList, BurndownView, CfdView, ChatRole,
        CloseSprintPreview, DependencyPicker, FollowUpsView, ItemDetailView, Keymap, LinkForm,
        MachinePicker, MovePicker, NewItemForm, NoteForm, PendingArchive, PendingUnplan,
        PlannerPreview, PromptForm, PromptPreview, RenameForm, ReworkForm, RoundDialog,
        SprintEditForm, SprintEventPrompt, SprintForm, SprintHistory, SprintReviewView, SprintView,
        StandupView, StartForm, StartMode, SwimlaneGroup, SwimlaneView,
    };
    use crate::tui::ui::i18n::{Locale, TEST_LOCALE, tr};
    use crate::tui::ui::test_support::*;
    use crate::tui::ui::{StatusText, draw};

    /// All of them, in the order of the enum.
    pub(in crate::tui::ui) const MODALS: [Modal; 38] = [
        Modal::PlannerPreview,
        Modal::Planner,
        Modal::Help,
        Modal::Burndown,
        Modal::Cfd,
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
        Modal::BatchMove,
        Modal::MovePicker,
        Modal::Dependencies,
        Modal::Away,
        Modal::Machines,
        Modal::TakeBack,
        Modal::Dropdown,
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
            Modal::PlannerPreview => {
                view.planner_open = true;
                let items = [r#"{"title":"做表单","kind":"story"}"#; 8].join(",");
                let plan = format!(r#"{{"days":7,"items":[{items}]}}"#);
                view.planner_preview = Some(PlannerPreview {
                    plan: crate::service::parse_plan(&plan, 14).expect("plan"),
                    warnings: Vec::new(),
                    scroll: Default::default(),
                });
                "y/⏎ Create sprint  • n/Esc Back"
            }
            Modal::Planner => {
                view.planner_open = true;
                view.planner.say(ChatRole::User, "登录\n".repeat(8));
                "⏎ Send  • Ctrl-G Generate plan  • Ctrl-L Clear chat  • Esc Close"
            }
            Modal::Help => {
                view.help_open = true;
                "↑/↓ Scroll  • ?/Esc Close"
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
                "Esc Close"
            }
            Modal::Cfd => {
                let points = vec![CfdPoint {
                    day: "2026-12-01".to_string(),
                    counts: vec![(Status::Ready, 1)],
                }];
                view.cfd = Some(CfdView { sprint, points });
                "Esc Close"
            }
            Modal::Swimlane => {
                view.swimlane = Some(SwimlaneView {
                    items: view.items.clone(),
                    filter: String::new(),
                    hidden: 0,
                    group_by: SwimlaneGroup::Kind,
                });
                "g Change grouping  • Esc Close"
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
                "a Add feedback  • w Write docs/review  • r Refresh  • Esc Close"
            }
            Modal::Retro => {
                view.retro = Some(retro_view());
                "d Draft  • e Edit  • w Write  • ↑/↓ Scroll  • r Refresh  • Esc Close"
            }
            Modal::FollowUps => {
                view.follow_ups = vec![follow_up(1, "S-1", "重试没有上限")];
                view.follow_up_list = Some(FollowUpsView::default());
                "n New item from it  • x Dismiss  • ↑/↓ Choose  • a Show all  • Esc Close"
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
                "w Write Markdown  • r Refresh  • Esc Close"
            }
            Modal::ItemDetail => {
                view.item_detail = Some(ItemDetailView {
                    item: view.items[0].clone(),
                    events: Vec::new(),
                    scroll: Default::default(),
                });
                "r Refresh  • Esc Close"
            }
            Modal::PendingDone => {
                view.items[0].acceptance = Some("- 会重试\n".repeat(6));
                view.pending_done = Some(key());
                "y Accept  • n/Esc Cancel"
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
                "c Cancel the review  • f Focus  • Esc Close"
            }
            Modal::PendingArchive => {
                view.pending_archive = Some(PendingArchive {
                    keys: vec![key()],
                    active: vec![(key(), Status::Review)],
                });
                "y Archive  • n/Esc Cancel"
            }
            Modal::PendingUnplan => {
                let mut item = view.items[0].clone();
                item.sprint_id = Some(sprint.id);
                let change = ScopeChange::of([&item], &sprint);
                view.pending_unplan = Some(PendingUnplan { sprint, change });
                "y To backlog  • n/Esc Cancel"
            }
            Modal::PromptPreview => {
                let text = "简报\n".repeat(60);
                view.prompt_preview = Some(PromptPreview {
                    text,
                    scroll: Default::default(),
                });
                "↑/↓ Scroll  • Esc Close"
            }
            Modal::PendingUnlink => {
                view.pending_unlink = Some(key());
                "y Unlink  • n/Esc Cancel"
            }
            Modal::BatchMove => {
                view.batch_move = Some(BatchMovePicker {
                    item_keys: vec![key()],
                    options: vec![Status::Ready, Status::Cancelled],
                    selected: 0,
                });
                "↑/↓ Choose  • ⏎ Move  • Esc Cancel"
            }
            Modal::MovePicker => {
                view.move_picker = Some(MovePicker {
                    item_key: key(),
                    from: Status::Backlog,
                    options: vec![Status::Ready, Status::Cancelled],
                    selected: 0,
                });
                "↑/↓ Choose  • ⏎ Move  • Esc Cancel"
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
                "↑/↓ Choose  • ⏎ Assign  • Esc Cancel"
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
                "y Take back  • n/Esc Cancel"
            }
            Modal::Away => {
                let item = view.items[0].clone();
                view.away = Some(AwayDialog {
                    plan: SendAway::sample("主机", item, dispatch_to("主机")),
                    scroll: Cell::default(),
                });
                "y Hand over  • k Keep them there  • n/Esc Cancel"
            }
            Modal::Dropdown => {
                // Over the form that it belongs to.
                open(view, Modal::NewItem);
                let form = NewItemForm {
                    field: NewItemField::Kind,
                    ..NewItemForm::default()
                };
                view.dropdown = form.dropdown();
                "↑/↓ Choose  • ⏎ Select  • Esc Cancel"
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
                "⏎ Edit in $EDITOR  • Tab Next field  • Shift-Tab Previous field  • Esc Cancel"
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
                "y Close sprint  • g Change goal outcome  • n/Esc Cancel"
            }
            Modal::SprintHistory => {
                let selected = SprintView::CurrentWork;
                view.sprint_history = Some(SprintHistory { selected });
                "↑/↓ Choose  • ⏎ View  • Esc Close"
            }
            Modal::Boards => {
                view.boards = vec![listed_board(1, "演示"), listed_board(2, "记账")];
                view.board_list = Some(BoardList { selected: 1 });
                "↑/↓ Choose  • ⏎ Switch  • Esc Close"
            }
            Modal::EventPrompt => {
                view.event_prompt = Some(SprintEventPrompt {
                    sprint,
                    event: ScrumEvent::SprintReview,
                    wrote: None,
                });
                "y/⏎ Sprint Review  • s Skip to Retrospective  • n/Esc Later"
            }
            Modal::Deleted => {
                view.is_deleted = true;
                view.boards = vec![listed_board(2, "记账")];
                "o/⏎ Other boards  • q/Esc Quit"
            }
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
            assert!(keys.ends_with("? Help  • q Quit"), "{keys}");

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
                for (_, description) in hints.iter().chain([&close]) {
                    let translated = tr(description) != *description;
                    assert_eq!(translated, locale == Locale::Zh, "{description}");
                }
                let close = format!("{} {}", close.0, tr(close.1));
                // Down to the smallest windows that can show the overlay at all.
                for (width, height) in [(30, 12), (80, 10), (80, 24), (200, 60)] {
                    let place = format!("{modal:?} {width}x{height}");
                    let (above, footer) = screen(&view, width, height);
                    assert!(footer.ends_with(&close), "{place}: {footer}");
                    // The help lists the keys of everything.
                    if modal == Modal::Help {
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
                    .map(|(key, description)| format!("{key} {}", tr(description)));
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
            (NewItemField::Description, "⏎ Edit in $EDITOR  • "),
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
        check(
            Modal::NoteForm,
            &|view| view.note_form.as_mut().unwrap().action = NoteAction::Unblock,
            "⏎ Unblock  • Esc Cancel",
        );
        check(
            Modal::EventPrompt,
            &|view| view.event_prompt.as_mut().unwrap().event = ScrumEvent::Retrospective,
            "y/⏎ Retrospective  • n/Esc Later",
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
            "y/⏎ Create sprint  • n/Esc Back",
        );
        check(
            Modal::SprintReview,
            &|view| view.sprint_review.as_mut().unwrap().feedback_input = Some(String::new()),
            "⏎ Add  • Esc Cancel",
        );
        let existing = "y Overwrite  • k Keep, counts as held  • n/Esc Cancel";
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
            "e Edit  • Tab/Space Actions  • w Write  • ↑/↓ Scroll  • r Refresh  • Esc Close";
        check(Modal::Retro, &change, expected);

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
        let take_out = "↑/↓ Choose  • ⏎ Assign  • Ctrl-O Take it out  • Esc Cancel";
        check(Modal::Machines, &selected("air", None), take_out);
        let is_back = "↑/↓ Choose  • ⏎ Assign  • Ctrl-O It is back  • Esc Cancel";
        check(Modal::Machines, &selected("air", Some(away)), is_back);
        // This computer gives the items to the others.
        let here = "↑/↓ Choose  • ⏎ Assign  • Esc Cancel";
        check(Modal::Machines, &selected("mini", None), here);
        check(
            Modal::TakeBack,
            &|view| {
                with_hub(view, None);
                let there = view.take_back.as_mut().unwrap().there.as_mut().unwrap();
                there.machine = "air".to_string();
            },
            "y Take back  • Ctrl-O Take it out  • n/Esc Cancel",
        );
        check(
            Modal::Away,
            &|view| view.away.as_mut().unwrap().plan.unfinished.clear(),
            "y Send away  • n/Esc Cancel",
        );
        check(Modal::Deleted, &|view| view.boards.clear(), "q/Esc Quit");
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
                "y Cancel the review  • n/Esc Back",
            ),
            (
                round(merge(), false),
                "c Cancel the merge  • f Focus  • Esc Close",
            ),
            (round(merge(), true), "y Cancel the merge  • n/Esc Back"),
            (round(review(ReviewState::Approved), false), "Esc Close"),
            // There is no agent yet.
            (
                round(Round::Start(queued_start(1, &["S-2"], 0)), false),
                "c Leave the queue  • Esc Close",
            ),
            (
                round(Round::Start(starting(1)), false),
                "c Cancel the start  • Esc Close",
            ),
            (
                round(dispatch(true), false),
                "c Cancel the start  • Esc Close",
            ),
            (
                round(dispatch(true), true),
                "y Cancel the start  • n/Esc Back",
            ),
            (round(dispatch(false), false), "Esc Close"),
        ] {
            check(Modal::Round, &round, expected);
        }

        // The keys of overlays that `[keys]` changes. Their own come first: `j` scrolls.
        for (modal, name, key, expected) in [
            (Modal::ItemDetail, "reload", "x", "x Refresh  • Esc Close"),
            (Modal::ItemDetail, "reload", "j", "Esc Close"),
            (Modal::Help, "help", "x", "↑/↓ Scroll  • x/Esc Close"),
            (Modal::Help, "help", "j", "↑/↓ Scroll  • Esc Close"),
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
            (Modal::SprintReview, "r Refresh  • Esc Close"),
            (Modal::Retro, "↑/↓ Scroll  • r Refresh  • Esc Close"),
            (Modal::Standup, "r Refresh  • Esc Close"),
            (Modal::FollowUps, "↑/↓ Choose  • a Show all  • Esc Close"),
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
            if !hints
                .iter()
                .any(|(_, description)| *description == SCROLL.1)
            {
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
}
