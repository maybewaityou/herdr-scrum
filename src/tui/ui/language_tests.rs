//! Draws everything that the TUI can show while the human writes nothing but Chinese
//! and digits. What is in English on the screen then is fixed text without a
//! translation.

use std::collections::BTreeMap;
use std::time::Instant;

use jiff::{SignedDuration, Timestamp, ToSpan, ZonedDateTime};

use super::details::draw_details;
use super::i18n::{Locale, TEST_LOCALE, tr, translate};
use super::modal_hints::tests::{MODALS, open, unpushed};
use super::test_support::*;
use super::{StatusText, draw, explain_in};
use crate::domain::dispatch::{Dispatch, SavedProgress};
use crate::domain::machine_choice::Lack;
use crate::domain::{
    AGENT_CHECKING, AGENT_QUEUED, AheadState, AutoReview, AutoReviewStep, Away, BlockedBy,
    CfdPoint, CheckRound, CheckState, Completion, CurrentRework, DodCheckResult, DodItem,
    DodStatus, Enforce, EntryVerdict, EventKind, FinalizeState, FollowUp, FollowUpState,
    GoalOutcome, GoalProgress, HubLink, HubStop, Item, ItemEvent, ItemFinalize, ItemKind,
    ItemReview, Message, OpenCheck, Presence, QueueChoice, QueuedStart, ReviewStages, ReviewState,
    Rework, ReworkBy, ReworkDetail, ReworkKind, ScrumEvent, Sprint, SprintProgress, SprintSnapshot,
    SprintState, StageState, StartState, Status, Steps, StopCause, Value,
};
use crate::herdr::AGENT_KINDS;
use crate::service::flow::Impediment;
use crate::service::increment::{ExcludedEntry, FeedbackEntry, IncrementEntry, UnfinishedEntry};
use crate::service::joined_boards::{CopyTrouble, MayChange};
use crate::service::live_connection::LiveState;
use crate::service::push::{NotPushed, PushPlan};
use crate::service::push_apart::{BoardPush, Outcome, Said, Why};
use crate::service::retro::{NewAction, ProposedAction, RetroRework, add_action, build_retro};
use crate::service::standup::{Block, StandupGoal};
use crate::service::{
    ArrivedReport, Changes, KeptText, PreparationStep, Recipient, Round, StandupItem, parse_plan,
};
use crate::store::{ProgressElsewhere, Store};
use crate::tui::app::{
    BoardColumn, BoardView, ChatRole, Dropdown, DropdownTarget, ItemDetailView, JoinedView, Keymap,
    LinkField, ListedBoard, MachineField, Modal, NewItemField, NewItemForm, NoteAction,
    PendingOperation, PushDialog, PushShows, RetroView, ReworkField, SentTo, SpawnKind,
    SprintChoice, SprintEditField, SprintField, SprintMode, SprintView, StartField, StartMode,
    SwimlaneGroup,
};

/// Wide enough for the whole header.
const BOARD: (u16, u16) = (200, 40);
/// High enough for all that is known about an item.
const ITEM: (u16, u16) = (160, 70);
/// High enough for the help.
const OVERLAY: (u16, u16) = (160, 180);

/// A state of the TUI, and the size of the window that shows it.
struct Screen {
    name: String,
    view: BoardView,
    size: (u16, u16),
}

#[derive(Default)]
struct Screens(Vec<Screen>);

impl Screens {
    fn sized(&mut self, name: impl Into<String>, view: BoardView, size: (u16, u16)) {
        let name = name.into();
        self.0.push(Screen { name, view, size });
    }

    /// The board as `change` leaves it.
    fn board(&mut self, name: impl Into<String>, change: impl FnOnce(&mut BoardView)) {
        let mut view = board();
        change(&mut view);
        self.sized(name, view, BOARD);
    }

    /// The first item in the state that `change` brings about, on its card, in the
    /// panel and in the overlay.
    fn item(&mut self, name: impl Into<String>, change: impl FnOnce(&mut BoardView)) {
        let name = name.into();
        let mut view = board();
        change(&mut view);
        view.show_details = true;
        let status = view.items[0].status;
        let columns = view.columns();
        let column = columns.iter().position(|column| match column {
            crate::tui::app::BoardColumn::Status(it) => *it == status,
            crate::tui::app::BoardColumn::Archived => false,
        });
        view.selected_col = column.unwrap_or(0);
        if view.items[0].archived_at.is_some() {
            view.selected_col = columns.len() - 1;
        }
        assert_eq!(view.selected_item().map(|item| item.id), Some(1), "{name}");
        let mut overlay = board();
        change_overlay(&mut overlay, &view);
        self.sized(format!("{name}, overlay"), overlay, ITEM);
        self.sized(name, view, ITEM);
    }

    fn overlay(&mut self, modal: Modal, name: &str, change: impl FnOnce(&mut BoardView)) {
        let mut view = board();
        open(&mut view, modal);
        if modal == Modal::Retro {
            // The one that the other tests share has English in it.
            view.retro = Some(quiet_retro());
        }
        change(&mut view);
        assert_eq!(view.active_modal(), Some(modal), "{name}");
        self.sized(format!("{modal:?}, {name}"), view, OVERLAY);
    }
}

/// Open the first item of `view`, with all that is known about it there.
fn change_overlay(overlay: &mut BoardView, view: &BoardView) {
    let item = view.items[0].clone();
    overlay.items = view.items.clone();
    overlay.now = view.now;
    overlay.hub = view.hub.clone();
    overlay.cycle_times = view.cycle_times.clone();
    overlay.events = view.events.clone();
    overlay.agent_status = view.agent_status.clone();
    overlay.agent_kinds = view.agent_kinds.clone();
    overlay.reviews = view.reviews.clone();
    overlay.finalizes = view.finalizes.clone();
    overlay.checks = view.checks.clone();
    overlay.acceptances_ahead = view.acceptances_ahead.clone();
    overlay.auto_reviews = view.auto_reviews.clone();
    overlay.completions = view.completions.clone();
    overlay.changes = view.changes.clone();
    overlay.stages = view.stages.clone();
    overlay.dod = view.dod.clone();
    overlay.follow_ups = view.follow_ups.clone();
    overlay.item_detail = Some(ItemDetailView {
        events: view.events.get(&item.id).cloned().unwrap_or_default(),
        item,
        scroll: Default::default(),
    });
}

fn text(text: &str) -> Option<String> {
    Some(text.to_string())
}

fn day(from_today: i64) -> String {
    let day = ZonedDateTime::now().date() + from_today.days();
    day.to_string()
}

fn sprint(id: i64, state: SprintState) -> Sprint {
    Sprint {
        id,
        name: format!("第{id}期"),
        goal: text("上传可靠"),
        starts_on: day(-3),
        ends_on: day(3),
        state,
        ..burndown_sprint()
    }
}

/// With a value in every field that the TUI shows.
fn item(id: i64, status: Status) -> Item {
    Item {
        id,
        key: format!("S-{id}"),
        title: "重试上传".to_string(),
        description: text("断网后重试"),
        acceptance: text("- 会重试\n- 有记录"),
        status,
        sprint_id: Some(1),
        workspace_id: text("1"),
        tab_id: text("1:2"),
        pane_id: text("1:3"),
        agent_name: text("甲"),
        labels: vec!["网络".to_string()],
        external_ref: text("#12"),
        created_at: "2026-12-10 08:00".to_string(),
        updated_at: "2026-12-10 08:00".to_string(),
        completed_at: text("2026-12-10 08:00"),
        due_on: text("2099-12-31"),
        estimate_minutes: Some(30),
        spent_minutes: Some(20),
        base_branch: text("主干"),
        goal_item: true,
        ..sample_view().items.remove(0)
    }
}

/// S-1 waits for S-2, blocks S-3 and is between them in the hierarchy.
/// Machines that are here, online, offline and not connected yet.
fn hub(listed_at: Timestamp) -> HubLink {
    let mut hub = HubLink::sample(listed_at);
    let names = ["笔记本", "主机", "工作站", "服务器"];
    for (machine, name) in hub.machines.iter_mut().zip(names) {
        machine.name = name.to_string();
    }
    hub.name = "主机".to_string();
    hub
}

fn board() -> BoardView {
    let mut items = vec![
        item(1, Status::Ready),
        item(2, Status::Ready),
        item(3, Status::Backlog),
    ];
    items[0].parent_id = Some(2);
    items[2].parent_id = Some(1);
    BoardView {
        board_name: "演示".to_string(),
        product_goal: text("人人都能上传"),
        sprint: Some(sprint(1, SprintState::Active)),
        sprints: vec![sprint(1, SprintState::Active)],
        progress: Some(SprintProgress::Points { done: 3, total: 8 }),
        items,
        dependencies: [(1, vec![2]), (3, vec![1])].into(),
        selected_col: 1,
        herdr_version: "herdr 0.9.5".to_string(),
        mouse: true,
        ..BoardView::default()
    }
}

/// The open board and one that waits for the human, where workers do this `work`.
fn other_boards(work: &str) -> Vec<ListedBoard> {
    let mut boards = vec![listed_board(1, "演示"), listed_board(2, "记账")];
    boards[1].overview.your_turns = ["S-1".to_string()].into();
    match work {
        "one that goes on" => {
            let start = PendingOperation::from(SpawnKind::Start);
            boards[1].pending.insert("S-2".to_string(), start);
        }
        "one that is over" => boards[1].has_report = true,
        _ => {}
    }
    boards
}

fn event(kind: EventKind, note: Option<&str>) -> ItemEvent {
    ItemEvent {
        id: 1,
        item_id: 1,
        at: "2026-12-10 08:00".to_string(),
        kind: kind.to_string(),
        from_status: Some(Status::InProgress),
        to_status: Some(Status::Review),
        note: note.map(str::to_string),
        edit: None,
        extra_changes: None,
        from_machine: None,
        rework: None,
    }
}

/// A Rework event of item 1, with `kind` when the record has one.
fn rework_event(
    kind: EventKind,
    note: &str,
    rework_kind: Option<ReworkKind>,
    agent_kind: Option<&str>,
) -> ItemEvent {
    ItemEvent {
        id: 1,
        item_id: 1,
        at: "2026-12-10T08:00:00Z".to_string(),
        kind: kind.to_string(),
        from_status: Some(Status::Review),
        to_status: Some(Status::InProgress),
        note: Some(note.to_string()),
        edit: None,
        extra_changes: None,
        from_machine: None,
        rework: (rework_kind.is_some() || agent_kind.is_some()).then(|| ReworkDetail {
            kind: rework_kind,
            agent_kind: agent_kind.map(str::to_string),
            commit: None,
        }),
    }
}

fn rework_view(
    view: &mut BoardView,
    by: ReworkBy,
    kind: Option<ReworkKind>,
    agent_kind: Option<&str>,
    count: usize,
) {
    let event_kind = match by {
        ReworkBy::Human => EventKind::ReworkRequested,
        ReworkBy::AutomaticReview => EventKind::AutoReworkRequested,
    };
    view.reworks.insert(
        1,
        CurrentRework {
            latest: Rework {
                at: "2026-12-10T08:00:00Z".to_string(),
                by,
                kind,
                agent_kind: agent_kind.map(str::to_string),
                reason: "缺少测试\n第二行".to_string(),
            },
            count,
        },
    );
    view.events.insert(
        1,
        vec![rework_event(
            event_kind,
            "缺少测试\n第二行",
            kind,
            agent_kind,
        )],
    );
}

/// `template` with something for each `{}`.
fn filled(template: &str) -> String {
    template.replace("{}", "甲")
}

fn review(state: ReviewState) -> ItemReview {
    let verdict = |text: &str, met: bool, note: Option<&str>| EntryVerdict {
        text: text.to_string(),
        met,
        note: note.map(str::to_string),
        checked_commit: None,
    };
    ItemReview {
        reviewer_agent: "乙".to_string(),
        agent_kind: None,
        instead_of: None,
        note: text("缺少测试"),
        criteria: vec![
            verdict("会重试", true, None),
            verdict("有记录", false, Some("没有大小")),
        ],
        ..finished_review(state)
    }
}

fn finalize(state: FinalizeState) -> ItemFinalize {
    ItemFinalize {
        agent: "丙".to_string(),
        state,
        note: text("有冲突"),
        ..pending_finalize(1)
    }
}

/// Every place in the Merge Queue: some items ahead, none, and its turn. The next one can also
/// be Prepared Ahead.
fn in_the_queue() -> [ItemFinalize; 7] {
    let starting = ItemFinalize {
        opened_at: text("2026-12-10 08:00"),
        ..queued_finalize(1, 0)
    };
    let prepared_ahead = |state| {
        let mut round = prepared_ahead(1, state);
        if let Some(prepared) = &mut round.prepared_ahead {
            (prepared.agent, prepared.note) = (text("丙"), text("说明"));
        }
        round
    };
    [
        queued_finalize(1, 2),
        queued_finalize(1, 0),
        starting,
        prepared_ahead(AheadState::Starting),
        prepared_ahead(AheadState::Preparing),
        prepared_ahead(AheadState::Ready),
        prepared_ahead(AheadState::Failed),
    ]
}

/// Every place in the Start Queue: it waits for items, for a merge, for room, or is next, and its
/// turn.
fn waiting_to_start() -> [QueuedStart; 5] {
    let mut unmerged = queued_behind(&["S-3", "S-4"], queued_start(1, &["S-2"], 0));
    for work in &mut unmerged.waits_for_merge {
        work.branch = "分支".to_string();
        work.base_branch = "主干".to_string();
    }
    [
        queued_start(1, &["S-2"], 0),
        unmerged,
        queued_start(1, &[], 2),
        queued_start(1, &[], 0),
        starting(1),
    ]
}

/// The same for another Machine, which can also be Offline.
fn waiting_for_another_machine() -> [QueuedStart; 5] {
    [
        queued_on("甲", true, queued_start(1, &["S-2"], 0)),
        queued_on("甲", false, queued_start(1, &[], 0)),
        queued_on("甲", true, queued_start(1, &[], 2)),
        queued_on("甲", true, queued_start(1, &[], 0)),
        queued_on("甲", true, starting(1)),
    ]
}

/// The same if the queue chooses the Machine, which it may not be able to.
fn waiting_for_a_chosen_machine() -> [QueuedStart; 9] {
    let anywhere = |queued| queued_anywhere("甲", queued);
    let without = |lack, ahead| queued_without(lack, queued_start(1, &[], ahead));
    let unknown = QueuedStart {
        choice: Some(QueueChoice::default()),
        ..queued_start(1, &[], 0)
    };
    [
        anywhere(queued_start(1, &["S-2"], 0)),
        anywhere(queued_start(1, &[], 0)),
        anywhere(starting(1)),
        anywhere(queued_on("甲", true, starting(1))),
        without(Lack::Room, 2),
        without(Lack::Room, 0),
        without(Lack::Online, 0),
        without(Lack::Machine, 0),
        unknown,
    ]
}

/// An item whose agent another Machine is to start: on its way, at work, and called off.
fn starting_elsewhere() -> [Round; 3] {
    let round = |started_at, is_open| Round::Dispatch {
        dispatch: Dispatch {
            started_at,
            ..dispatch_to("甲")
        },
        is_open,
    };
    let now = jiff::Timestamp::now();
    [
        round(None, true),
        round(Some(now), false),
        round(None, false),
    ]
}

/// What is saved here of an item at another Machine, and which one was asked for the rest.
fn saved_elsewhere() -> Vec<(String, Option<SavedProgress>, Option<String>)> {
    let saved = |changes: Option<&str>, changes_left_out| {
        Some(SavedProgress {
            machine: "甲".to_string(),
            changes: changes.map(str::to_string),
            changes_left_out,
            ..SavedProgress::sample(&item(1, Status::InProgress))
        })
    };
    let all = [
        ("nothing saved", None),
        ("saved with changes", saved(Some("2"), false)),
        ("saved without changes", saved(None, false)),
        ("saved, changes left out", saved(None, true)),
    ];
    let both = all.into_iter().flat_map(|(name, saved)| {
        [None, text("甲")].map(|from| {
            let name = format!("{name}, asked: {}", from.is_some());
            (name, saved.clone(), from)
        })
    });
    both.collect()
}

fn check_round(state: CheckState) -> CheckRound {
    CheckRound {
        opened_at: text("2026-12-10 08:00"),
        tab_id: text("1:4"),
        commit: text("1234567"),
        note: text(CheckRound::STOPPED),
        ..super::test_support::check_round(state, "")
    }
}

fn dod() -> DodStatus {
    let entry = |text: &str| DodItem {
        text: text.to_string(),
        check: Some("make".to_string()),
    };
    let verdict = |text: &str, met: bool| EntryVerdict {
        text: text.to_string(),
        met,
        note: None,
        checked_commit: None,
    };
    let result = |text: &str, passed: bool, exit_code: Option<i32>| DodCheckResult {
        text: text.to_string(),
        command: "make".to_string(),
        passed,
        exit_code,
        output: "第3行".to_string(),
        commit: None,
        machine: None,
    };
    DodStatus::build(
        &[entry("测试通过"), entry("格式正确"), entry("文档更新")],
        Enforce::default(),
        &[verdict("测试通过", true), verdict("格式正确", false)],
        Some((
            "2026-12-10 08:00",
            &[
                result("测试通过", true, Some(0)),
                result("格式正确", false, Some(2)),
                result("文档更新", false, None),
            ],
        )),
    )
}

type Change = Box<dyn Fn(&mut BoardView)>;

/// What can happen to the copy of the board of another Machine.
fn joined_boards() -> Vec<(String, Change)> {
    fn joined(view: &mut BoardView) -> &mut JoinedView {
        view.joined.as_mut().expect("joined")
    }
    fn hub(view: &mut BoardView) -> &mut HubLink {
        joined(view).hub.as_mut().expect("connected")
    }
    let mut changes: Vec<(&str, Change)> = vec![
        ("fine", Box::new(|_| {})),
        (
            "which can be changed from here",
            Box::new(|view| {
                joined(view).may_change = MayChange::Yes;
                let pending = PendingOperation {
                    kind: SpawnKind::Change,
                    step: None,
                    sent: Some(SentTo {
                        machine: "工作站".to_string(),
                        what: StatusText::verbatim("阻塞 S-1：已发给 工作站…"),
                    }),
                };
                view.pending.insert("S-1".to_string(), pending);
            }),
        ),
        (
            "without a copy",
            Box::new(|view| {
                joined(view).made_at = None;
                view.items.clear();
                view.no_items = true;
            }),
        ),
        (
            "without items",
            Box::new(|view| {
                view.items.clear();
                view.no_items = true;
            }),
        ),
        (
            "which is offline",
            Box::new(|view| hub(view).machines[0].online = false),
        ),
        (
            "with only the timer",
            Box::new(|view| joined(view).live.state = LiveState::Off),
        ),
        (
            "without both",
            Box::new(|view| {
                joined(view).live.state = LiveState::Off;
                joined(view).timer_runs = false;
            }),
        ),
        (
            "revoked",
            Box::new(|view| hub(view).stopped = Some(HubStop::Revoked)),
        ),
        (
            "with another protocol",
            Box::new(|view| hub(view).stopped = Some(HubStop::Protocol(1))),
        ),
    ];
    for since in [None, Some(SignedDuration::from_mins(3))] {
        changes.push((
            "without the hub",
            Box::new(move |view| {
                let since = since.map(|since| view.now - since);
                joined(view).live.state = LiveState::Disconnected;
                joined(view).live.since = since;
            }),
        ));
    }
    let troubles = [
        CopyTrouble::Newer {
            program: "9.1.0".to_string(),
            schema: 99,
        },
        CopyTrouble::NotJoined,
        CopyTrouble::WrongSignature,
        CopyTrouble::Damaged,
        CopyTrouble::Older,
        CopyTrouble::Other("磁盘已满".to_string()),
    ];
    let troubles = troubles.into_iter().map(|trouble| {
        let name = format!("{trouble:?}");
        let change = move |view: &mut BoardView| joined(view).trouble = Some(trouble.clone());
        (name, Box::new(change) as Change)
    });
    let changes = changes.into_iter();
    let changes = changes.map(|(name, change)| (name.to_string(), change));
    changes.chain(troubles).collect()
}

fn boards(screens: &mut Screens) {
    screens.board("as it opens", |_| {});
    screens.board("nothing on it", |view| view.items.clear());
    for closed in [false, true] {
        screens.board(format!("a new board, sprint closed: {closed}"), |view| {
            view.items.clear();
            view.no_items = true;
            if closed {
                view.sprints[0].state = SprintState::Closed;
                view.sprint_view = SprintView::Sprint(1);
            }
        });
    }
    for typing in [false, true] {
        screens.board(
            format!("a filter without a match, typing: {typing}"),
            |view| {
                view.filter = "没有".to_string();
                view.filter_mode = typing;
            },
        );
    }
    screens.board("details without an item", |view| {
        view.items.clear();
        view.show_details = true;
    });
    screens.board("columns out of the flow", |view| {
        view.show_cancelled = true;
        view.show_archived = true;
        view.items[1].archived_at = text("2026-12-10 08:00");
    });
    screens.board("items count", |view| {
        view.progress = Some(SprintProgress::Items { done: 3, total: 8 });
    });
    screens.board("no sprint", |view| {
        view.sprint = None;
        view.progress = None;
    });
    for left in [0, 1, -2] {
        screens.board(format!("sprint ends in {left} days"), |view| {
            view.sprint.as_mut().unwrap().ends_on = day(left);
        });
    }
    screens.board("a filter", |view| view.filter = "重试".to_string());
    screens.board("typing a filter", |view| view.filter_mode = true);
    for clear_filter in [true, false] {
        screens.board(format!("marked items, filter: {clear_filter}"), |view| {
            view.marked = ["S-1".to_string()].into();
            if clear_filter {
                view.filter = "重试".to_string();
            }
        });
    }
    for sprint_id in [None, Some(1)] {
        screens.board(format!("marked items to plan, {sprint_id:?}"), |view| {
            view.items[0].sprint_id = sprint_id;
            view.marked = ["S-1".to_string()].into();
        });
    }
    screens.board("an archived item is marked", |view| {
        view.show_archived = true;
        view.items[0].archived_at = text("2026-12-10 08:00");
        view.marked = ["S-1".to_string()].into();
    });
    screens.board("somebody waits", |view| {
        view.your_turns = ["S-1".to_string()].into();
    });
    for work in ["none", "one that goes on", "one that is over"] {
        screens.board(format!("another board waits, with work: {work}"), |view| {
            view.boards = other_boards(work);
            view.your_turns = ["S-1".to_string()].into();
        });
        // Here, the header has less room.
        let mut view = board();
        view.boards = other_boards(work);
        screens.sized(format!("the same, narrow: {work}"), view, (80, 24));
    }
    for (name, change) in joined_boards() {
        screens.board(format!("the board of another machine, {name}"), |view| {
            show_joined(view, "工作站");
            change(view);
        });
    }
    screens.board("all items", |view| view.sprint_view = SprintView::All);
    for (id, state) in (2..).zip([
        SprintState::Planned,
        SprintState::Active,
        SprintState::Closed,
        SprintState::Cancelled,
    ]) {
        screens.board(format!("a sprint that is {state}"), |view| {
            view.sprints.push(sprint(id, state));
            view.sprint_view = SprintView::Sprint(id);
        });
    }
    for width in [200, 40, 30, 24] {
        let mut view = board();
        view.new_version = true;
        screens.sized(format!("new version, {width} columns"), view, (width, 40));
    }
}

fn items(screens: &mut Screens) {
    for status in [
        Status::Backlog,
        Status::Ready,
        Status::InProgress,
        Status::Blocked,
        Status::Review,
        Status::Done,
        Status::Cancelled,
    ] {
        screens.item(format!("{status}"), |view| {
            view.show_cancelled = true;
            view.items[0].status = status;
        });
    }
    for minutes in [12, 3 * 60, 2 * 24 * 60] {
        screens.item(format!("in progress for {minutes} minutes"), |view| {
            view.items[0].status = Status::InProgress;
            let_pass(view, minutes);
        });
    }
    screens.item("done with a cycle time", |view| {
        view.items[0].status = Status::Done;
        view.cycle_times.insert(1, cycle(68));
    });
    for by in [BlockedBy::Human, BlockedBy::Agent] {
        screens.item(format!("blocked by {}", by.as_str()), |view| {
            view.items[0].status = Status::Blocked;
            view.items[0].blocked_by = Some(by);
        });
    }
    for kind in ItemKind::ALL {
        screens.item(kind.as_str(), |view| view.items[0].kind = kind);
    }
    for name in ["主机", "笔记本", "工作站", "服务器", "旧机器"] {
        screens.item(format!("assigned to {name}"), |view| {
            view.now = Timestamp::now();
            view.hub = Some(hub(view.now));
            view.items[0].machine = text(name);
        });
    }
    screens.item("offline for too long", |view| {
        view.now = Timestamp::now();
        let mut hub = hub(view.now);
        hub.machines[2].last_seen_at = Some(view.now - SignedDuration::from_mins(45));
        view.hub = Some(hub);
        view.items[0].status = Status::InProgress;
        view.items[0].machine = text("工作站");
        view.work_by_machine = [("工作站".to_string(), vec!["S-1".to_string()])].into();
    });
    screens.item("archived", |view| {
        view.show_archived = true;
        view.items[0].archived_at = text("2026-12-10 08:00");
    });
    screens.item("bare", |view| {
        let bare = Item {
            description: None,
            acceptance: None,
            points: None,
            sprint_id: None,
            workspace_id: None,
            tab_id: None,
            pane_id: None,
            agent_name: None,
            estimate_minutes: None,
            goal_item: false,
            ..item(1, Status::Ready)
        };
        view.items[0] = bare;
    });
    screens.item("overdue", |view| {
        view.items[0].due_on = text("2020-01-01");
    });
    for status in ["working", "blocked", "done", "idle", "unknown", "checking"] {
        screens.item(format!("agent {status}"), |view| {
            view.agent_status.insert(1, status.to_string());
        });
    }
    screens.item("unsaved", |view| {
        let kept = KeptText {
            problem: text("标题为空"),
            path: "docs/S-1.md".to_string(),
        };
        view.unsaved.insert(1, kept);
    });
    for queued in waiting_to_start()
        .into_iter()
        .chain(waiting_for_another_machine())
        .chain(waiting_for_a_chosen_machine())
    {
        let name = [Some(queued.standing()), queued.chosen()];
        let name = name.map(|says| says.map_or(String::new(), |says| says.to_string()));
        screens.item(name.join(" "), |view| {
            view.queued_starts.insert(1, queued);
        });
    }
    for (checks, review) in [
        (StageState::Open, StageState::Open),
        (StageState::Passed(None), StageState::Open),
        (StageState::Passed(None), StageState::Passed(None)),
    ] {
        screens.item(format!("checks: {checks:?}, review: {review:?}"), |view| {
            view.items[0].status = Status::Review;
            let stages = ReviewStages {
                checks: Some(checks),
                review: Some(review),
                is_accepted: false,
            };
            view.stages.insert(1, stages);
        });
    }
    for files in [1, 7] {
        screens.item(format!("changes in {files} files"), |view| {
            view.items[0].status = Status::Review;
            let changes = changes(131, 36);
            view.changes.insert(1, Changes { files, ..changes });
        });
    }
    screens.item("arrived report", |view| {
        let report = ArrivedReport {
            machine: "甲".to_string(),
            sent_at: day(0),
            problem: None,
        };
        view.arrived_reports.insert(1, report);
    });
    for (name, saved, awaited_from) in saved_elsewhere() {
        for reported_at in [None, Some(jiff::Timestamp::now())] {
            let name = format!("{name}, reported: {}", reported_at.is_some());
            screens.item(name, |view| {
                let dispatch = Dispatch {
                    started_at: Some(jiff::Timestamp::now()),
                    reported_at,
                    ..dispatch_to("甲")
                };
                view.dispatches.insert(1, dispatch);
                let elsewhere = ProgressElsewhere {
                    saved: saved.clone(),
                    awaited_from: awaited_from.clone(),
                };
                view.elsewhere.insert(1, elsewhere);
            });
        }
    }
    for (check, status) in [
        (OpenCheck::Running, AGENT_CHECKING),
        (OpenCheck::Running, "blocked"),
        (OpenCheck::Queued { ahead: 2 }, AGENT_QUEUED),
    ] {
        screens.item(format!("{check:?} elsewhere, {status}"), |view| {
            let there = Dispatch {
                started_at: Some(jiff::Timestamp::now()),
                check: Some(check),
                ..dispatch_to("甲")
            };
            view.dispatches.insert(1, there);
            view.agent_status.insert(1, status.to_string());
        });
    }
    screens.item("not ready", |view| {
        let problems = [
            "no acceptance criteria",
            "no description",
            "not estimated",
            "{} points is above {}; split it",
            "{} open dependency",
            "{} open dependencies",
        ];
        let problems = problems.map(|template| {
            let values = ["1", "2"].map(|value| Value::Text(value.to_string()));
            Message::parts(template, values.to_vec())
        });
        view.not_ready.insert(1, problems.into());
    });
    for step in [
        None,
        Some(PreparationStep::CopyFiles(3)),
        Some(PreparationStep::Setup("make".to_string())),
        Some(PreparationStep::Done),
    ] {
        for kind in [
            SpawnKind::Start,
            SpawnKind::Review,
            SpawnKind::Finalize,
            SpawnKind::Rework,
            SpawnKind::Prompt,
        ] {
            screens.item(format!("{kind:?} at {step:?}"), |view| {
                let step = step.clone().map(|step| (step, Instant::now()));
                let pending = PendingOperation {
                    kind,
                    step,
                    sent: None,
                };
                view.pending.insert("S-1".to_string(), pending);
            });
        }
    }
    reworks_in_items(screens);
}

fn reworks_in_items(screens: &mut Screens) {
    for (kind, by, agent_kind) in [
        (
            ReworkKind::Review,
            ReworkBy::AutomaticReview,
            Some("claude"),
        ),
        (ReworkKind::Checks, ReworkBy::AutomaticReview, None),
        (ReworkKind::Merge, ReworkBy::AutomaticReview, None),
        (ReworkKind::Human, ReworkBy::Human, None),
    ] {
        screens.item(format!("returned, {kind:?}"), |view| {
            view.items[0].status = Status::InProgress;
            rework_view(view, by, Some(kind), agent_kind, 2);
        });
    }
    for by in [ReworkBy::AutomaticReview, ReworkBy::Human] {
        screens.item(format!("old return, {by:?}"), |view| {
            view.items[0].status = Status::InProgress;
            rework_view(view, by, None, None, 1);
        });
    }
    screens.item("returned, blocked", |view| {
        view.items[0].status = Status::Blocked;
        rework_view(
            view,
            ReworkBy::AutomaticReview,
            Some(ReworkKind::Merge),
            None,
            2,
        );
    });
    screens.item("returned, in Review again", |view| {
        view.items[0].status = Status::Review;
        rework_view(
            view,
            ReworkBy::AutomaticReview,
            Some(ReworkKind::Review),
            Some("claude"),
            1,
        );
    });
}

fn items_in_review(screens: &mut Screens) {
    let mut in_review = |name: String, change: &dyn Fn(&mut BoardView)| {
        screens.item(name, |view| {
            view.items[0].status = Status::Review;
            change(view);
        });
    };
    let reported = Completion::Reported {
        event_id: 9,
        at: String::new(),
        summary: "加了重试".to_string(),
    };
    for completion in [reported, Completion::Missing] {
        in_review(format!("{completion:?}"), &|view| {
            view.completions.insert(1, completion.clone());
        });
    }
    for state in [
        ReviewState::Pending,
        ReviewState::Approved,
        ReviewState::Rejected,
        ReviewState::Cancelled,
    ] {
        in_review(format!("review {state:?}"), &|view| {
            view.reviews.insert(1, review(state));
        });
    }
    for state in [
        FinalizeState::Pending,
        FinalizeState::Completed,
        FinalizeState::Failed,
        FinalizeState::Cancelled,
    ] {
        in_review(format!("finalize {state:?}"), &|view| {
            view.finalizes.insert(1, finalize(state));
        });
    }
    for round in in_the_queue() {
        in_review(round.standing().to_string(), &|view| {
            view.finalizes.insert(1, round.clone());
            let accepting = auto_review(1, AutoReviewStep::Accepting);
            view.auto_reviews.insert(1, accepting);
        });
    }
    in_review("stopped Finalizer".to_string(), &|view| {
        let stopped = ItemFinalize {
            stopped_at: text("2026-12-10 08:00"),
            ..finalize(FinalizeState::Pending)
        };
        view.finalizes.insert(1, stopped);
    });
    in_review("Definition of Done".to_string(), &|view| {
        view.dod.insert(1, dod());
    });
    for state in [
        CheckState::Pending,
        CheckState::Running,
        CheckState::Passed,
        CheckState::Failed,
        CheckState::Cancelled,
    ] {
        in_review(format!("checks {state:?}"), &|view| {
            view.checks.insert(1, check_round(state));
        });
    }
    in_review("checks not begun".to_string(), &|view| {
        let round = CheckRound {
            opened_at: None,
            ..check_round(CheckState::Pending)
        };
        view.checks.insert(1, round);
    });
    in_review("checks queued".to_string(), &|view| {
        let round = CheckRound {
            ahead: Some(2),
            ..check_round(CheckState::Pending)
        };
        view.checks.insert(1, round);
        view.agent_status.insert(1, AGENT_QUEUED.to_string());
    });
    in_review("the checks of its acceptance queued".to_string(), &|view| {
        view.acceptances_ahead.insert(1, 2);
    });
    in_review("checks never ran".to_string(), &|view| {
        let round = CheckRound {
            note: text(CheckRound::NEVER_RAN),
            ..check_round(CheckState::Cancelled)
        };
        view.checks.insert(1, round);
    });

    for step in AutoReviewStep::ALL {
        for tab in [None, text("1:4")] {
            in_review(format!("auto review {step:?} in {tab:?}"), &|view| {
                let mut review = auto_review(1, step);
                review.opened_at = tab.clone();
                review.tab_id = tab.clone();
                view.auto_reviews.insert(1, review);
            });
        }
    }
    for minutes in [Some(300), Some(10_080), Some(60), None] {
        in_review(format!("a fallback for {minutes:?}"), &|view| {
            let round = ItemReview {
                agent_kind: text("pi"),
                instead_of: Some(shortage(minutes)),
                ..review(ReviewState::Pending)
            };
            view.reviews.insert(1, round);
        });
    }
    for note in AutoReview::NOTES.iter().copied().map(filled) {
        for cause in [StopCause::Failed, StopCause::ReworkLimit] {
            in_review(format!("auto review {cause:?}: {note}"), &|view| {
                let mut review = auto_review(1, AutoReviewStep::Stopped);
                review.stop_cause = Some(cause);
                review.note = Some(note.clone());
                view.auto_reviews.insert(1, review);
            });
        }
    }
    for cause in StopCause::ALL {
        in_review(format!("auto review {cause:?}"), &|view| {
            let mut review = auto_review(1, AutoReviewStep::Stopped);
            review.stop_cause = Some(cause);
            review.note = text("甲");
            view.auto_reviews.insert(1, review);
        });
    }
}

/// An item with everything an expanded card can show, in every column.
fn expanded_cards(screens: &mut Screens) {
    for status in Status::ALL {
        screens.item(format!("expanded {status}"), |view| {
            view.show_cancelled = true;
            view.items[0].status = status;
            rework_view(
                view,
                ReworkBy::AutomaticReview,
                Some(ReworkKind::Review),
                Some("claude"),
                1,
            );
            view.steps.insert(1, Steps { done: 2, total: 5 });
            view.completions.insert(
                1,
                Completion::Reported {
                    event_id: 9,
                    at: String::new(),
                    summary: "完成了 **重试**".to_string(),
                },
            );
            view.reviews.insert(1, review(ReviewState::Rejected));
            view.blocked_reasons.insert(
                1,
                ItemEvent {
                    id: 9,
                    item_id: 1,
                    at: "2026-12-10 08:00".to_string(),
                    kind: "blocked".to_string(),
                    from_status: Some(Status::InProgress),
                    to_status: Some(Status::Blocked),
                    note: Some("等待接口密钥".to_string()),
                    edit: None,
                    extra_changes: None,
                    from_machine: None,
                    rework: None,
                },
            );
            view.refresh_card_more();
            let column = view
                .columns()
                .iter()
                .position(|column| *column == BoardColumn::Status(status))
                .expect("column");
            view.select_column(column);
            view.toggle_expand();
        });
    }
    screens.item("expanded archived", |view| {
        view.show_archived = true;
        view.items[0].archived_at = text("2026-12-10 08:00");
        view.refresh_card_more();
        let column = view
            .columns()
            .iter()
            .position(|column| *column == BoardColumn::Archived)
            .expect("archived column");
        view.select_column(column);
        view.toggle_expand();
    });
}

fn histories(screens: &mut Screens) {
    for kind in EventKind::ALL {
        let own = kind.note_templates().into_iter().map(filled);
        for note in ["没有账号".to_string()].into_iter().chain(own) {
            screens.item(format!("{kind}: {note}"), |view| {
                let events = vec![event(*kind, Some(&note))];
                view.events.insert(1, events);
            });
        }
    }
    for (from, to) in [(None, Some(Status::Backlog)), (Some(Status::Done), None)] {
        screens.item(format!("from {from:?} to {to:?}"), |view| {
            let mut event = event(EventKind::Moved, None);
            (event.from_status, event.to_status) = (from, to);
            view.events.insert(1, vec![event]);
        });
    }
    for (kind, by, agent_kind) in [
        (
            ReworkKind::Review,
            ReworkBy::AutomaticReview,
            Some("claude"),
        ),
        (ReworkKind::Checks, ReworkBy::AutomaticReview, None),
        (ReworkKind::Merge, ReworkBy::AutomaticReview, None),
        (ReworkKind::Human, ReworkBy::Human, None),
    ] {
        let event_kind = match by {
            ReworkBy::Human => EventKind::ReworkRequested,
            ReworkBy::AutomaticReview => EventKind::AutoReworkRequested,
        };
        screens.item(format!("returned with a kind, {kind:?}"), |view| {
            view.events.insert(
                1,
                vec![rework_event(event_kind, "缺少测试", Some(kind), agent_kind)],
            );
        });
    }
    screens.item("follow-ups", |view| {
        view.follow_ups = follow_ups();
        let origin = FollowUp {
            state: FollowUpState::Filed,
            filed_as: text("S-1"),
            ..follow_up(4, "S-2", "重试上传")
        };
        view.follow_ups.push(origin);
    });
}

fn overlays(screens: &mut Screens) {
    for (work, days) in [
        ("none", 3),
        ("one that goes on", 0),
        ("one that is over", -2),
    ] {
        screens.overlay(Modal::Boards, work, |view| {
            view.boards = other_boards(work);
            let sprint = &mut view.boards[1].overview.sprint;
            sprint.as_mut().unwrap().0.ends_on = day(days);
            view.boards[0].overview.sprint = None;
        });
    }
    screens.overlay(Modal::Boards, "of other machines", |view| {
        view.boards = other_boards("none");
        for (board, made_at) in view.boards.iter_mut().zip([None, Some(Timestamp::now())]) {
            board.overview.joined = Some(joined_overview("工作站", made_at, None));
        }
    });
    screens.overlay(
        Modal::Deleted,
        "which was that of another machine",
        |view| {
            view.was_joined = true;
        },
    );
    screens.overlay(Modal::Deleted, "without another board", |view| {
        view.boards.clear();
    });
    for modal in MODALS {
        screens.overlay(modal, "as it opens", |_| {});
        // Here it can be scrolled.
        let mut view = board();
        open(&mut view, modal);
        view.retro = view.retro.map(|_| quiet_retro());
        screens.sized(format!("{modal:?}, low"), view, (160, 14));
    }
    forms(screens);
    dialogs(screens);
    planner(screens);
    charts(screens);
    reports(screens);
}

fn forms(screens: &mut Screens) {
    for sprint in [
        SprintChoice::Auto,
        SprintChoice::Current,
        SprintChoice::Backlog,
    ] {
        screens.overlay(Modal::NewItem, sprint.label(), |view| {
            let form = view.new_item.as_mut().unwrap();
            form.sprint = sprint;
            form.description = "第1行\n第2行".to_string();
        });
    }
    for kind in ItemKind::ALL {
        screens.overlay(Modal::NewItem, kind.as_str(), |view| {
            view.new_item.as_mut().unwrap().kind = kind;
        });
    }
    for field in [
        NewItemField::Kind,
        NewItemField::Priority,
        NewItemField::Sprint,
        NewItemField::Difficulty,
    ] {
        screens.overlay(Modal::Dropdown, &format!("{field:?}"), |view| {
            let form = NewItemForm {
                field,
                ..NewItemForm::default()
            };
            view.dropdown = form.dropdown();
        });
    }
    screens.overlay(Modal::Dropdown, "agents", |view| {
        view.dropdown = Some(Dropdown {
            target: DropdownTarget::AgentKind,
            title: "Agent",
            options: AGENT_KINDS.map(str::to_string).into(),
            selected: 0,
            current: 1,
        });
    });
    for (mode, count) in [
        (StartMode::Start, 1),
        (StartMode::Start, 2),
        (StartMode::Review, 1),
    ] {
        screens.overlay(Modal::StartForm, &format!("{mode:?} {count}"), |view| {
            let form = view.start_form.as_mut().unwrap();
            form.mode = mode;
            form.dry_run = count == 1;
            if mode == StartMode::Start {
                let plan = waiting_to_start().into_iter().enumerate();
                let plan = plan.skip(if count == 1 { 3 } else { 0 });
                form.plan = plan
                    .map(|(id, it)| planned(&format!("S-{id}"), it))
                    .collect();
            }
            form.item_keys = (1..=count).map(|id| format!("S-{id}")).collect();
        });
    }
    screens.overlay(Modal::StartForm, "a review with a fallback", |view| {
        let form = view.start_form.as_mut().unwrap();
        (form.mode, form.fallback) = (StartMode::Review, text("pi"));
    });
    // What Enter does depends on the field.
    for field in [NewItemField::Kind, NewItemField::Create] {
        screens.overlay(Modal::NewItem, &format!("{field:?}"), |view| {
            view.new_item.as_mut().unwrap().field = field;
        });
    }
    for field in [StartField::Agent, StartField::DryRun, StartField::Start] {
        screens.overlay(Modal::StartForm, &format!("{field:?}"), |view| {
            view.start_form.as_mut().unwrap().field = field;
        });
    }
    screens.overlay(Modal::StartForm, "only waits", |view| {
        let form = view.start_form.as_mut().unwrap();
        form.field = StartField::Start;
        let [queued, ..] = waiting_to_start();
        form.plan = vec![planned("S-1", queued)];
    });
    screens.overlay(Modal::StartForm, "another machine", |view| {
        let form = view.start_form.as_mut().unwrap();
        form.plan = waiting_for_another_machine()
            .map(|queued| planned("S-1", queued))
            .into();
    });
    screens.overlay(Modal::StartForm, "queued for another machine", |view| {
        let form = view.start_form.as_mut().unwrap();
        form.plan = waiting_for_another_machine()
            .map(|queued| kept("S-2", queued))
            .into();
    });
    screens.overlay(Modal::StartForm, "a chosen machine", |view| {
        let form = view.start_form.as_mut().unwrap();
        let new = waiting_for_a_chosen_machine().map(|queued| planned("S-1", queued));
        let queued = waiting_for_a_chosen_machine().map(|queued| kept("S-2", queued));
        form.plan = new.into_iter().chain(queued).collect();
    });
    screens.overlay(Modal::StartForm, "some are queued already", |view| {
        let form = view.start_form.as_mut().unwrap();
        form.plan = waiting_to_start().map(|queued| kept("S-2", queued)).into();
        form.plan.push(planned("S-1", starting(1)));
    });
    screens.overlay(Modal::LinkForm, "Link", |view| {
        view.link_form.as_mut().unwrap().field = LinkField::Link;
    });
    for field in [ReworkField::Reason, ReworkField::Send] {
        screens.overlay(Modal::ReworkForm, &format!("{field:?}"), |view| {
            view.rework_form.as_mut().unwrap().field = field;
        });
    }
    for field in [SprintField::Mode, SprintField::Start] {
        for mode in [SprintMode::StartNow, SprintMode::PlanOnly] {
            let name = format!("{field:?}, {mode:?}");
            screens.overlay(Modal::SprintForm, &name, |view| {
                let form = view.sprint_form.as_mut().unwrap();
                (form.field, form.mode) = (field, mode);
            });
        }
    }
    screens.overlay(Modal::SprintEditForm, "Save", |view| {
        view.sprint_edit_form.as_mut().unwrap().field = SprintEditField::Save;
    });
    for field in [MachineField::Color, MachineField::Save] {
        screens.overlay(Modal::MachineForm, &format!("{field:?}"), |view| {
            view.machine_form.as_mut().unwrap().field = field;
        });
    }
    screens.overlay(Modal::MachineForm, "with an alias", |view| {
        view.machine_form.as_mut().unwrap().alias = "书房".to_string();
    });
    screens.overlay(Modal::ReworkForm, "to a running agent", |view| {
        let form = view.rework_form.as_mut().unwrap();
        form.recipient = Recipient::Linked("甲".to_string());
        form.text = "缺少测试".to_string();
    });
    screens.overlay(Modal::ReworkForm, "because its machine is away", |view| {
        view.rework_form.as_mut().unwrap().recipient = Recipient::InsteadOf("甲".to_string());
    });
    screens.overlay(Modal::ReworkForm, "to another machine", |view| {
        view.rework_form.as_mut().unwrap().recipient = Recipient::Elsewhere("甲".to_string());
    });
    screens.overlay(Modal::ReworkForm, "on a joined board", |view| {
        view.rework_form.as_mut().unwrap().recipient = Recipient::AsFoundOn("甲".to_string());
    });
    screens.overlay(Modal::NoteForm, "unblock", |view| {
        view.note_form.as_mut().unwrap().action = NoteAction::Unblock;
    });
    for asks in [false, true] {
        screens.overlay(Modal::NoteForm, &format!("written, {asks}"), |view| {
            view.note_form.as_mut().unwrap().text = "缺少账号".to_string();
            view.asks_to_discard = asks;
        });
    }
}

/// The question whether to push, and everything that can come of it.
fn push_dialogs(screens: &mut Screens) {
    let text = |text: &str| text.to_string();
    let plan = |items, change: fn(&mut PushPlan)| {
        let mut plan = PushPlan::sample("/远程/演示", unpushed(items));
        change(&mut plan);
        PushShows::Plan(Box::new(plan))
    };
    let began = |plan: &PushPlan| BoardPush::sample(plan, None);
    let sample = PushPlan::sample("/远程/演示", unpushed(1));
    let mut shown = vec![
        ("asking", PushShows::Asking),
        ("one item", plan(1, |_| {})),
        ("nothing", plan(0, |_| {})),
        ("no item", plan(0, |plan| plan.unpushed.commits = 1)),
        ("new branch", plan(2, |plan| plan.remote_commit = None)),
        (
            "several addresses",
            plan(1, |plan| {
                plan.addresses.push("/远程/另一个".to_string());
                plan.compared_with = Some("/远程/演示".to_string());
            }),
        ),
        ("under way", PushShows::UnderWay(Box::new(began(&sample)))),
        (
            "pushed, nothing left",
            PushShows::Pushed(Box::new(BoardPush::sample(
                &sample,
                Some(Outcome::Pushed {
                    left: 0,
                    warnings: Vec::new(),
                }),
            ))),
        ),
        (
            "pushed, some left",
            PushShows::Pushed(Box::new(BoardPush::sample(
                &sample,
                Some(Outcome::Pushed {
                    left: 2,
                    warnings: Vec::new(),
                }),
            ))),
        ),
    ];
    let (branch, remote, place) = (text("主干"), text("远程"), text("远程/主干"));
    let (command, limit) = (text("/命令"), std::time::Duration::from_secs(60));
    for why in [
        NotPushed::NoRemote {
            branch: branch.clone(),
            command: command.clone(),
        },
        NotPushed::NoAnswer {
            branch: branch.clone(),
            remote: remote.clone(),
            said: text("无法连接"),
        },
        NotPushed::NoAnswerInTime {
            remote: remote.clone(),
            limit,
            command: command.clone(),
        },
        NotPushed::Behind {
            branch: branch.clone(),
            remote: remote.clone(),
            there: branch.clone(),
            commits: 2,
            command,
        },
        NotPushed::Moving {
            branch: branch.clone(),
            remote: remote.clone(),
        },
        NotPushed::AnotherPlace {
            branch: branch.clone(),
            place: place.clone(),
        },
        NotPushed::UnderWay {
            place: place.clone(),
        },
        NotPushed::Interrupted {
            place: place.clone(),
        },
        NotPushed::Refused {
            branch: branch.clone(),
            remote: remote.clone(),
            how: text("状态 1"),
            needs_password: false,
        },
        NotPushed::Refused {
            branch: branch.clone(),
            remote: remote.clone(),
            how: text("状态 1"),
            needs_password: true,
        },
        NotPushed::TookTooLong {
            branch,
            remote,
            limit,
        },
    ] {
        let why = explain_in(&BoardView::default(), &why.into(), &Keymap::default());
        for push in [None, Some(Box::new(began(&sample)))] {
            let said = match push {
                Some(_) => Said::sample("校验失败\n"),
                None => Said::default(),
            };
            let why = why.clone();
            shown.push(("failed", PushShows::Failed { push, why, said }));
        }
    }
    for (name, shows) in shown {
        screens.overlay(Modal::Push, name, |view| {
            view.push_dialog = Some(PushDialog::new(shows));
        });
    }

    for items in [0, 1, 3] {
        screens.board(format!("{items} items not pushed"), |view| {
            view.unpushed = unpushed(items);
            view.unpushed.commits += 1;
        });
    }
    screens.board("a push is under way", |view| {
        view.push = Some(began(&sample))
    });
    screens.board("a push has failed", |view| {
        let why = Why::Other(text("磁盘已满"));
        let outcome = Some(Outcome::Failed(why));
        view.push = Some(BoardPush {
            outcome,
            ..began(&sample)
        });
    });
}

fn dialogs(screens: &mut Screens) {
    for (name, minutes) in [("connected", 0), ("without contact", 10)] {
        screens.overlay(Modal::Machines, name, |view| {
            view.now = Timestamp::now();
            let hub = hub(view.now - SignedDuration::from_mins(minutes));
            let picker = view.machine_picker.as_mut().unwrap();
            let names = hub.machines.iter().map(|machine| machine.name.clone());
            picker.known = names.collect();
            picker.only_known = true;
            view.hub = Some(hub);
        });
    }
    screens.overlay(Modal::Machines, "without a live connection", |view| {
        view.now = Timestamp::now();
        let mut hub = hub(view.now);
        hub.machines[0].without_live_since = Some(view.now - SignedDuration::from_mins(2));
        let picker = view.machine_picker.as_mut().unwrap();
        picker.known = hub.machines.iter().map(|it| it.name.clone()).collect();
        picker.only_known = true;
        view.hub = Some(hub);
    });
    for keep in [false, true] {
        screens.overlay(Modal::Machines, &format!("away, {keep}"), |view| {
            view.now = Timestamp::now();
            let mut hub = hub(view.now);
            let since = view.now - SignedDuration::from_mins(5);
            hub.machines[0].away = Some(Away { since, keep });
            let picker = view.machine_picker.as_mut().unwrap();
            picker.known = hub.machines.iter().map(|it| it.name.clone()).collect();
            picker.only_known = true;
            view.hub = Some(hub);
        });
    }
    let offline = Presence::Offline(SignedDuration::from_mins(12));
    for presence in [Presence::Online, offline] {
        screens.overlay(Modal::Away, &format!("{presence:?}"), |view| {
            view.away.as_mut().unwrap().plan.presence = presence;
        });
    }
    for (name, saved, awaited_from) in saved_elsewhere() {
        screens.overlay(Modal::Away, &name, |view| {
            let unfinished = &mut view.away.as_mut().unwrap().plan.unfinished;
            unfinished[0].1.started_at = Some(Timestamp::now());
            unfinished[0].2 = ProgressElsewhere {
                saved,
                awaited_from,
            };
        });
    }
    push_dialogs(screens);
    screens.overlay(Modal::Away, "nothing there", |view| {
        view.away.as_mut().unwrap().plan.unfinished.clear();
    });
    for status in Status::ALL {
        for presence in [Presence::Online, offline, Presence::Unknown] {
            for has_reported in [false, true] {
                let name = format!("{status:?}, {presence:?}, {has_reported}");
                screens.overlay(Modal::TakeBack, &name, |view| {
                    let there = view.take_back.as_mut().unwrap().there.as_mut().unwrap();
                    there.item.status = status;
                    there.presence = presence;
                    there.has_reported = has_reported;
                });
            }
        }
    }
    for (name, saved, _) in saved_elsewhere() {
        screens.overlay(Modal::TakeBack, &name, |view| {
            let there = view.take_back.as_mut().unwrap().there.as_mut().unwrap();
            there.saved = saved;
        });
    }
    screens.overlay(Modal::TakeBack, "not there any more", |view| {
        view.take_back.as_mut().unwrap().there = None;
    });
    screens.overlay(Modal::PendingCloseSprint, "items elsewhere", |view| {
        view.pending_close_sprint.as_mut().unwrap().elsewhere_count = 1;
    });
    screens.overlay(Modal::PendingArchive, "many", |view| {
        let active = Status::BOARD.map(|status| ("S-1".to_string(), status));
        view.pending_archive.as_mut().unwrap().active = active.into();
    });
    for filter in ["", "重试", "没有"] {
        screens.overlay(Modal::Dependencies, &format!("filter {filter}"), |view| {
            let picker = view.dependency_picker.as_mut().unwrap();
            picker.items = (2..)
                .zip(Status::ALL)
                .map(|(id, it)| item(id, it))
                .collect();
            picker.items[0].archived_at = text("2026-12-10 08:00");
            picker.filter = filter.to_string();
        });
    }
    screens.overlay(Modal::MovePicker, "every status", |view| {
        let picker = view.move_picker.as_mut().unwrap();
        picker.options = [&Status::BOARD[..], &[Status::Cancelled]].concat();
    });
    screens.overlay(Modal::SprintHistory, "every state", |view| {
        for (id, state) in (2..).zip([
            SprintState::Planned,
            SprintState::Closed,
            SprintState::Cancelled,
        ]) {
            let velocity_points = (state == SprintState::Closed).then_some(8);
            view.sprints.push(Sprint {
                velocity_points,
                ..sprint(id, state)
            });
        }
    });
    for goal_met in [
        Some(GoalOutcome::Yes),
        Some(GoalOutcome::Partial),
        Some(GoalOutcome::No),
    ] {
        screens.overlay(
            Modal::PendingCloseSprint,
            &format!("{goal_met:?}"),
            |view| {
                let preview = view.pending_close_sprint.as_mut().unwrap();
                preview.goal_met = goal_met;
                preview.goal_progress = GoalProgress { done: 1, total: 2 };
            },
        );
    }
    screens.overlay(Modal::EventPrompt, "after the review", |view| {
        let prompt = view.event_prompt.as_mut().unwrap();
        prompt.event = ScrumEvent::Retrospective;
        prompt.wrote = text("docs/review/1.md");
    });
    for confirms in [false, true] {
        let [queued, _, starting_merge, .., ready, _] = in_the_queue();
        let [waits, .., starts] = waiting_to_start();
        let [waits_there, ..] = waiting_for_another_machine();
        let [waits_for_any, _, starts_chosen, ..] = waiting_for_a_chosen_machine();
        let [on_its_way, ..] = starting_elsewhere();
        for (name, round) in [
            ("a review", Round::Review(review(ReviewState::Pending))),
            ("a merge", Round::Merge(finalize(FinalizeState::Pending))),
            ("a wait", Round::Merge(queued)),
            ("a wait of what is ready", Round::Merge(ready)),
            ("a start", Round::Merge(starting_merge)),
            ("a wait to start", Round::Start(waits)),
            ("the start of an agent", Round::Start(starts)),
            ("a wait for another machine", Round::Start(waits_there)),
            ("a wait for any machine", Round::Start(waits_for_any)),
            ("the start on a chosen machine", Round::Start(starts_chosen)),
            ("a start on another machine", on_its_way),
        ] {
            let name = format!("{name} that goes on, asks: {confirms}");
            screens.overlay(Modal::Round, &name, |view| {
                let mut reviewing = auto_review(1, AutoReviewStep::Reviewing);
                reviewing.review_id = Some(1);
                view.auto_reviews.insert(1, reviewing);
                let dialog = view.round_dialog.as_mut().unwrap();
                (dialog.round, dialog.confirms) = (round, confirms);
            });
        }
    }
    let reviews = [
        ReviewState::Approved,
        ReviewState::Rejected,
        ReviewState::Cancelled,
    ];
    let merges = [
        FinalizeState::Completed,
        FinalizeState::Failed,
        FinalizeState::Cancelled,
    ];
    let reviews = reviews.map(|state| Round::Review(review(state)));
    let merges = merges.map(|state| Round::Merge(finalize(state)));
    let starts = [
        StartState::Started,
        StartState::Failed,
        StartState::Cancelled,
    ];
    let starts = starts.map(|state| {
        Round::Start(QueuedStart {
            state,
            ..starting(1)
        })
    });
    let [_, ended @ ..] = starting_elsewhere();
    let rounds = reviews.into_iter().chain(merges).chain(starts);
    for round in rounds.chain(ended) {
        let name = format!("over: {}", round.standing());
        screens.overlay(Modal::Round, &name, |view| {
            view.round_dialog.as_mut().unwrap().round = round;
        });
    }
    screens.overlay(Modal::Round, "just started", |view| {
        let mut review = review(ReviewState::Pending);
        review.requested_at = jiff::Timestamp::now().to_string();
        view.round_dialog.as_mut().unwrap().round = Round::Review(review);
    });
    let reported = Completion::Reported {
        event_id: 9,
        at: String::new(),
        summary: "加了重试".to_string(),
    };
    for (name, completion, state, checks) in [
        ("reported", Some(reported), None, CheckState::Passed),
        (
            "missing",
            Some(Completion::Missing),
            Some(ReviewState::Rejected),
            CheckState::Running,
        ),
        (
            "approved",
            None,
            Some(ReviewState::Approved),
            CheckState::Failed,
        ),
    ] {
        screens.overlay(Modal::PendingDone, name, |view| {
            view.completions.extend(completion.map(|it| (1, it)));
            view.reviews.extend(state.map(|state| (1, review(state))));
            view.checks.insert(1, check_round(checks));
            view.dod.insert(1, dod());
            view.items[0].acceptance = text("- 会重试\n- 有记录");
        });
    }
    screens.overlay(Modal::PendingDone, "without the worktree", |view| {
        view.dod.insert(1, dod());
        let values = ["S-1", "命令"].map(String::from);
        let why = Message::new(CheckRound::WORKTREE_GONE, values);
        view.done_obstacle = Some(translate(&why));
    });
    screens.overlay(Modal::PendingDone, "on another machine", |view| {
        show_joined(view, "工作站");
        view.dod.insert(1, dod());
    });
}

fn planner(screens: &mut Screens) {
    screens.overlay(Modal::Planner, "at work", |view| {
        view.planner.busy = true;
        view.planner.say(ChatRole::Assistant, "要重试几次？");
    });
    screens.overlay(Modal::PlannerPreview, "every kind", |view| {
        let mut plan = parse_plan(r#"{"days":7,"items":[{"title":"一"}]}"#, 7).expect("plan");
        plan.goal = text("上传可靠");
        let first = plan.items.remove(0);
        plan.items = ItemKind::ALL
            .into_iter()
            .map(|kind| {
                let mut item = first.clone();
                item.kind = kind;
                item.points = (kind != ItemKind::Spike).then_some(3);
                item.existing_key = (kind == ItemKind::Bug).then(|| "S-2".to_string());
                item.goal_item = kind == ItemKind::Story;
                item
            })
            .collect();
        view.planner_preview.as_mut().unwrap().plan = plan;
    });
}

fn charts(screens: &mut Screens) {
    for state in [
        SprintState::Planned,
        SprintState::Active,
        SprintState::Closed,
        SprintState::Cancelled,
    ] {
        screens.overlay(Modal::Burndown, &format!("{state}"), |view| {
            let burndown = view.burndown.as_mut().unwrap();
            burndown.sprint = sprint(1, state);
            burndown.today = ZonedDateTime::now().date();
            burndown.snapshots = (0..3)
                .map(|offset| SprintSnapshot {
                    sprint_id: 1,
                    day: day(offset - 3),
                    remaining_points: 8 - offset as u32,
                    done_points: offset as u32,
                })
                .collect();
        });
        screens.overlay(Modal::Cfd, &format!("{state}"), |view| {
            let cfd = view.cfd.as_mut().unwrap();
            cfd.sprint = sprint(1, state);
            cfd.points = vec![CfdPoint {
                day: day(-3),
                counts: Status::BOARD.map(|status| (status, 2)).into(),
            }];
        });
    }
    screens.overlay(Modal::Cfd, "no history", |view| {
        view.cfd.as_mut().unwrap().points.clear();
    });
    for state in [
        SprintState::Planned,
        SprintState::Active,
        SprintState::Closed,
        SprintState::Cancelled,
    ] {
        screens.overlay(Modal::Flow, &format!("{state}"), |view| {
            let flow = view.flow.as_mut().unwrap();
            flow.sprint = sprint(1, state);
            let item = crate::service::flow::FlowItem {
                key: "S-1".to_string(),
                development_minutes: Some(60),
                review_minutes: Some(30),
                merge_minutes: Some(10),
                total_minutes: Some(100),
                reworks: 1,
                machine: Some("mini".to_string()),
                machine_alias: Some("M6 主机".to_string()),
                points: Some(3),
            };
            let summary = crate::service::flow::FlowSummary {
                completed: 1,
                development: crate::service::flow::FlowStageStats {
                    count: 1,
                    median_minutes: Some(60),
                    average_minutes: Some(60),
                    longest_minutes: Some(60),
                    longest_key: Some("S-1".to_string()),
                },
                review: crate::service::flow::FlowStageStats {
                    count: 1,
                    median_minutes: Some(30),
                    average_minutes: Some(30),
                    longest_minutes: Some(30),
                    longest_key: Some("S-1".to_string()),
                },
                merge: crate::service::flow::FlowStageStats {
                    count: 1,
                    median_minutes: Some(10),
                    average_minutes: Some(10),
                    longest_minutes: Some(10),
                    longest_key: Some("S-1".to_string()),
                },
                total: crate::service::flow::FlowStageStats {
                    count: 1,
                    median_minutes: Some(100),
                    average_minutes: Some(100),
                    longest_minutes: Some(100),
                    longest_key: Some("S-1".to_string()),
                },
            };
            flow.report = crate::service::flow::FlowReport {
                items: vec![item],
                machines: vec![crate::service::flow::FlowMachine {
                    machine: Some("mini".to_string()),
                    machine_alias: Some("M6 主机".to_string()),
                    summary: summary.clone(),
                }],
                summary,
                merge_capacity: crate::service::flow::MergeCapacity {
                    merges: 2,
                    gaps: 1,
                    average_gap_minutes: Some(30.0),
                    merges_per_hour: Some(2.0),
                    average_in_progress: Some(1.5),
                },
            };
        });
    }
    screens.overlay(Modal::Flow, "no items", |view| {
        let flow = view.flow.as_mut().unwrap();
        flow.report = crate::service::flow::FlowReport {
            items: Vec::new(),
            summary: Default::default(),
            machines: Vec::new(),
            merge_capacity: Default::default(),
        };
    });
    for group in [
        SwimlaneGroup::Kind,
        SwimlaneGroup::Label,
        SwimlaneGroup::Agent,
    ] {
        screens.overlay(Modal::Swimlane, &format!("{group:?}"), |view| {
            let lane = view.swimlane.as_mut().unwrap();
            lane.group_by = group;
            lane.items = ItemKind::ALL
                .map(|kind| Item {
                    kind,
                    agent_name: None,
                    labels: Vec::new(),
                    ..item(1, Status::Ready)
                })
                .into();
        });
    }
    for (name, filter, hidden) in [("empty", "", 0), ("a filter", "没有", 3)] {
        screens.overlay(Modal::Swimlane, name, |view| {
            let lane = view.swimlane.as_mut().unwrap();
            lane.items.clear();
            lane.filter = filter.to_string();
            lane.hidden = hidden;
        });
    }
    for (name, size) in [("narrow", (50, 30)), ("low", (200, 12))] {
        let mut view = board();
        open(&mut view, Modal::Swimlane);
        view.swimlane.as_mut().unwrap().items = ItemKind::ALL
            .map(|kind| Item {
                kind,
                ..item(1, Status::Ready)
            })
            .into();
        screens.sized(format!("Swimlane, {name}"), view, size);
    }
}

fn reports(screens: &mut Screens) {
    screens.overlay(Modal::Standup, "everything", |view| {
        let entry = |id: i64, status: Status, block| StandupItem {
            key: format!("S-{id}"),
            title: "重试上传".to_string(),
            status,
            points: Some(3),
            agent: text("甲"),
            agent_status: text("working"),
            machine: None,
            note: block,
        };
        let blocks = [
            (Some(BlockedBy::Human), Some(5), Some("没有账号")),
            (Some(BlockedBy::Agent), Some(50), Some("agent blocked")),
            (Some(BlockedBy::Human), None, None),
            (None, None, None),
        ];
        let blocked = blocks.map(|(by, hours, reason)| {
            let reason = reason.map(str::to_string);
            entry(3, Status::Blocked, Some(Block { by, hours, reason }))
        });
        let mut blocked = Vec::from(blocked);
        blocked[0].machine = text("笔记本");
        let mut yesterday = entry(1, Status::Done, None);
        yesterday.machine = text("甲");
        let report = &mut view.standup.as_mut().unwrap().report;
        report.yesterday = vec![yesterday];
        report.today = vec![entry(2, Status::InProgress, None)];
        report.sprint_goal = Some(StandupGoal {
            sprint: "第1期".to_string(),
            goal: text("上传可靠"),
            done: 1,
            total: 2,
            open: blocked.clone(),
        });
        report.blockers = blocked;
    });
    for outcome in [GoalOutcome::Yes, GoalOutcome::Partial, GoalOutcome::No] {
        screens.overlay(Modal::SprintReview, outcome.label(), |view| {
            let review = &mut view.sprint_review.as_mut().unwrap().review;
            review.sprint = Sprint {
                goal_met: Some(outcome),
                goal_note: text("还差一项"),
                ..sprint(1, SprintState::Closed)
            };
            review.product_goal = text("人人都能上传");
            review.goal_progress = GoalProgress { done: 1, total: 2 };
            let entry = |branch: Option<&str>, commit: Option<&str>| IncrementEntry {
                key: "S-1".to_string(),
                title: "重试上传".to_string(),
                kind: ItemKind::Story,
                points: Some(3),
                goal_item: true,
                completed_at: None,
                branch: branch.map(str::to_string),
                merge_commit: commit.map(str::to_string),
                dod: dod(),
            };
            review.increment = vec![
                entry(Some("1/2"), Some("1234567")),
                entry(Some("1/2"), None),
                entry(None, Some("1234567")),
                entry(None, None),
            ];
            let reasons = [
                Message::new("Definition of Done not met: {}", ["测试通过".to_string()]),
                Message::new(
                    "accepted with --force; the Definition of Done was not checked",
                    [],
                ),
            ];
            review.excluded = reasons
                .map(|reason| ExcludedEntry {
                    entry: entry(None, None),
                    reason,
                })
                .into();
            review.unfinished = Status::BOARD
                .map(|status| UnfinishedEntry {
                    key: "S-2".to_string(),
                    title: "记录日志".to_string(),
                    status,
                    points: Some(2),
                })
                .into();
            review.feedback = vec![FeedbackEntry {
                key: "S-3".to_string(),
                title: "再快一点".to_string(),
                status: Status::Backlog,
            }];
            review.follow_ups = follow_ups();
            review.tag = text("1.0");
        });
    }
    screens.overlay(Modal::SprintReview, "feedback", |view| {
        view.sprint_review.as_mut().unwrap().feedback_input = text("再快一点");
    });
    screens.overlay(Modal::SprintReview, "a document", |view| {
        view.sprint_review.as_mut().unwrap().existing = text("docs/review/1.md");
    });

    screens.overlay(Modal::FollowUps, "all", |view| {
        view.follow_ups = follow_ups();
        view.follow_up_list.as_mut().unwrap().all = true;
    });
    screens.overlay(Modal::FollowUps, "none open", |view| {
        view.follow_ups = follow_ups().split_off(1);
    });
    screens.overlay(Modal::FollowUps, "none", |view| view.follow_ups.clear());

    for outcome in [None, Some(GoalOutcome::Partial)] {
        screens.overlay(Modal::Retro, &format!("{outcome:?}"), |view| {
            view.retro = Some(eventful_retro(outcome));
        });
    }
    screens.overlay(Modal::Retro, "a document", |view| {
        view.retro.as_mut().unwrap().existing = text("docs/retro/1.md");
    });
    screens.overlay(Modal::Retro, "drafting", |view| {
        let work = &mut view.retro.as_mut().unwrap().work;
        work.drafting = true;
        work.notes.actions = vec![ProposedAction {
            text: "先问清楚".to_string(),
            selected: true,
        }];
    });
    screens.overlay(Modal::Retro, "not written", |view| {
        let work = &mut view.retro.as_mut().unwrap().work;
        (work.changed, work.notes.went_well) = (true, "- 测试快了".to_string());
    });
    screens.overlay(Modal::Retro, "discards", |view| {
        view.retro.as_mut().unwrap().asks_to_discard_notes = true;
    });
}

/// The Retrospective of a sprint in which nothing happened, with an action of its own
/// and one of the sprint before.
pub(super) fn quiet_retro() -> RetroView {
    let mut store = Store::open_in_memory().expect("store");
    let board = store.get_or_create_board("1", "演示", None).unwrap();
    let mut started = |name: &str| {
        let sprint = store.start_sprint(board.id, name, 7, Some("上传可靠"));
        let sprint = sprint.unwrap();
        let action = NewAction {
            text: "先问清楚".to_string(),
            acceptance: None,
            priority: 2,
            points: None,
        };
        add_action(&mut store, &board, &sprint, action).unwrap();
        store.close_sprint_with_goal(board.id, None, None).unwrap();
        sprint
    };
    started("第1期");
    let sprint = started("第2期");
    RetroView {
        retro: build_retro(&store, &board, &sprint).unwrap(),
        ..retro_view()
    }
}

/// The Retrospective of a sprint in which everything happened.
fn eventful_retro(outcome: Option<GoalOutcome>) -> RetroView {
    let mut view = quiet_retro();
    let retro = &mut view.retro;
    retro.sprint.goal_met = outcome;
    retro.sprint.goal_note = text("还差一项");
    retro.sprint.goal_progress = Some(GoalProgress { done: 1, total: 2 });
    retro.sprint.capacity_points = Some(9);
    retro.sprint.committed_points = outcome.map(|_| 8);
    retro.remaining_points = Some(5);
    retro.items = vec![item(1, Status::Done)];
    retro.carryover = vec![(item(2, Status::Backlog), Status::InProgress)];
    retro.reworks = [ReworkBy::Human, ReworkBy::AutomaticReview]
        .map(|by| RetroRework {
            key: "S-1".to_string(),
            title: "重试上传".to_string(),
            rework: Rework {
                at: String::new(),
                by,
                kind: None,
                agent_kind: None,
                reason: "缺少测试".to_string(),
            },
        })
        .into();
    retro.impediments = [(5, BlockedBy::Human, 0), (50, BlockedBy::Agent, 2)]
        .map(|(hours, by, escalations)| Impediment {
            key: "S-1".to_string(),
            title: "重试上传".to_string(),
            reason: text("没有账号"),
            raised_by: by.as_str(),
            from: String::new(),
            to: None,
            hours,
            resolution: None,
            escalations,
        })
        .into();
    for (stage, minutes) in retro.stages.iter_mut().zip([30, 90, 3000, 0]) {
        stage.items = 1;
        stage.minutes = minutes;
        stage.longest = (minutes > 0).then(|| ("S-1".to_string(), minutes));
    }
    view
}

/// The rows of the screen, and of the panel as if it were high enough for all in it.
fn drawn(screen: &Screen) -> Vec<Vec<String>> {
    let (width, height) = screen.size;
    let mut rows = screen_cells(width, height, |frame| draw(frame, &screen.view));
    if screen.view.show_details {
        rows.extend(screen_cells(width, height, |frame| {
            draw_details(frame, &screen.view, frame.area());
        }));
    }
    rows
}

/// What stays as it is in Chinese: the names of keys and programs, and the terms that
/// the Chinese pages in `docs/` leave in English too. The names of the agents come on top.
const KEPT: &[&str] = &[
    "Agent",
    "Backlog",
    "Backspace",
    "Ctrl",
    "EDITOR",
    "End",
    "Enter",
    "Esc",
    "Git",
    "Herdr",
    "Home",
    "Markdown",
    "PgDn",
    "PgUp",
    "Product",
    "Scrum",
    "Shift",
    "Space",
    "Tab",
    "WIP",
    "cherry",
    "herdr",
    "hjkl",
    "pick",
    "setup",
    "squash",
    "tag",
    "worktree",
];

/// The English words in a row, apart from commands, paths and what is [`KEPT`].
fn english(row: &str) -> Vec<String> {
    // Every other part is a command between backticks.
    let text = row.split('`').step_by(2).collect::<Vec<_>>().join(" ");
    let tokens = text.split(|it: char| !it.is_ascii_graphic());
    let tokens = tokens.filter(|token| !token.starts_with("docs/") && !token.starts_with("--"));
    let mut found = Vec::new();
    for token in tokens {
        let mut before = ' ';
        for part in token.split_inclusive(|it: char| !it.is_ascii_alphabetic()) {
            let word = part.trim_end_matches(|it: char| !it.is_ascii_alphabetic());
            // A single letter is a key or belongs to `S-1`, but not in `5h`.
            let is_word = word.len() > 1 || (word.len() == 1 && before.is_ascii_digit());
            if is_word && !KEPT.contains(&word) && !AGENT_KINDS.contains(&word) {
                found.push(word.to_string());
            }
            before = part.chars().last().unwrap_or(' ');
        }
    }
    found
}

/// Fails with each English word on the Chinese screens, and a row that has it.
fn assert_in_chinese(add: fn(&mut Screens)) {
    TEST_LOCALE.set(Some(Locale::Zh));
    let mut screens = Screens::default();
    add(&mut screens);
    let mut found = BTreeMap::new();
    for screen in &screens.0 {
        for row in drawn(screen).iter().map(|row| row.concat()) {
            for word in english(&row) {
                found.entry(word).or_insert_with(|| {
                    let row = row.split_whitespace().collect::<Vec<_>>().join(" ");
                    format!("{}: {row}", screen.name)
                });
            }
        }
    }
    assert!(
        found.is_empty(),
        "draw these with `tr` or `fill`, and add the Chinese to src/tui/ui/i18n.rs: {found:#?}"
    );
}

#[test]
fn the_board_has_no_english_in_chinese() {
    assert_in_chinese(boards);
}

#[test]
fn an_item_has_no_english_in_chinese() {
    assert_in_chinese(items);
}

#[test]
fn an_item_in_review_has_no_english_in_chinese() {
    assert_in_chinese(items_in_review);
}

#[test]
fn an_expanded_card_has_no_english_in_chinese() {
    assert_in_chinese(expanded_cards);
}

#[test]
fn a_history_has_no_english_in_chinese() {
    assert_in_chinese(histories);
}

#[test]
fn an_overlay_has_no_english_in_chinese() {
    assert_in_chinese(overlays);
}

#[test]
fn english_is_told_from_what_stays_as_it_is() {
    for (row, words) in [
        ("│描述:  3点 · P2 · S-1│ Ctrl-G 生成 • Agent claude", vec![]),
        ("运行 `herdr-scrum report`，写入 docs/review/1.md", vec![]),
        ("用 --force 接受；按 h/l 和 j/k", vec![]),
        ("description: 重试 5h", vec!["description", "h"]),
        ("3pt · review · force", vec!["pt", "review", "force"]),
    ] {
        assert_eq!(english(row), words, "{row}");
    }
}

/// An item with every field that the details have.
fn item_with_all_fields() -> BoardView {
    let mut view = board();
    view.items[0].status = Status::Blocked;
    view.items[0].blocked_by = Some(BlockedBy::Human);
    view.selected_col = 3;
    let reported = Completion::Reported {
        event_id: 9,
        at: String::new(),
        summary: "加了重试".to_string(),
    };
    view.completions.insert(1, reported);
    view.reviews.insert(1, review(ReviewState::Approved));
    view.finalizes.insert(1, finalize(FinalizeState::Failed));
    view.checks.insert(1, check_round(CheckState::Passed));
    view.dod.insert(1, dod());
    let accepted = event(EventKind::AutoAccepted, Some("甲"));
    view.events.insert(1, vec![accepted]);
    view.not_ready
        .insert(1, vec![Message::new("no description", [])]);
    let pending = PendingOperation {
        kind: SpawnKind::Start,
        step: None,
        sent: None,
    };
    view.pending.insert("S-1".to_string(), pending);
    view
}

/// Checks that the content of each field starts `width` columns after its name does.
fn assert_aligned(rows: &[Vec<String>], left: usize, names: &[String], width: usize) {
    for name in names {
        let mut inside = rows.iter().filter_map(|row| row.get(left..));
        let row = inside.find(|row| row.concat().starts_with(name.as_str()));
        let row = row.unwrap_or_else(|| panic!("no {name}"));
        let gap = &row[width - 1];
        let first = &row[width];
        assert!(gap == " " && !first.trim().is_empty(), "{}", row.concat());
    }
}

#[test]
fn the_fields_of_the_panel_are_aligned() {
    let labels = [
        "description",
        "acceptance",
        "report",
        "review",
        "accepted",
        "finalize",
        "checks",
        "DoD",
        "not ready",
        "goal",
        "pending",
        "sprint",
        "blocked by",
        "blocks",
        "parent",
        "children",
        "link",
        "base branch",
        "labels",
        "due",
        "time",
        "blocked",
    ];
    let view = item_with_all_fields();
    for locale in [Locale::En, Locale::Zh] {
        TEST_LOCALE.set(Some(locale));
        let rows = screen_cells(160, 70, |frame| draw_details(frame, &view, frame.area()));
        let names = labels.map(|label| format!("{}:", tr(label)));
        assert_aligned(&rows, 1, &names, 13);
    }
}

#[test]
fn the_fields_of_the_full_details_are_aligned_in_chinese() {
    let labels = [
        "sprint",
        "labels",
        "external_ref",
        "link",
        "base branch",
        "accepted",
        "blocked",
        "created",
        "updated",
        "completed",
    ];
    TEST_LOCALE.set(Some(Locale::Zh));
    let mut view = board();
    change_overlay(&mut view, &item_with_all_fields());
    let rows = screen_cells(ITEM.0, ITEM.1, |frame| draw(frame, &view));
    let corners = rows.iter();
    let left = corners.filter_map(|row| row.iter().position(|cell| cell == "╭"));
    let left = left.min().expect("the overlay") + 1;
    let names = labels.map(|label| format!("  {} ", tr(label)));
    assert_aligned(&rows, left, &names, 15);
}
