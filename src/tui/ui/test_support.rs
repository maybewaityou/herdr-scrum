//! Fixtures shared by the store tests.

use jiff::{SignedDuration, Timestamp};
use ratatui::Frame;
use ratatui::Terminal;
use ratatui::backend::TestBackend;
use ratatui::buffer::Buffer;
use ratatui::layout::{Position, Rect};
use ratatui::text::Span;

use crate::domain::ItemKind;
use crate::domain::dispatch::{Base, Dispatch};
use crate::domain::machine_choice::Lack;
use crate::domain::{
    AgentRole, AgentWait, AheadState, AutoReview, AutoReviewStep, Board, CheckRound, CheckState,
    Destination, EntryVerdict, FinalizeState, FollowUp, FollowUpSource, FollowUpState, HubLink,
    Item, ItemFinalize, ItemReview, JoinedBoard, NewItem, PreparedAhead, QueueChoice, QueuedStart,
    ReviewState, Shortage, Sprint, SprintProgress, SprintState, StartState, Status, UnmergedWork,
};
use crate::service::joined_boards::MayChange;
use crate::service::live_connection::{LiveState, LiveStatus};
use crate::service::retro::build_retro;
use crate::service::{BoardOverview, Changes, JoinedOverview};
use crate::store::{CycleTime, Store};
use crate::tui::app::{
    BoardView, JoinedView, ListedBoard, PlannedOutcome, PlannedStart, RetroView,
};
use crate::tui::ui::StatusText;
use crate::tui::ui::theme::selection_bg;

pub(super) fn sample_view() -> BoardView {
    let item = Item {
        id: 1,
        board_id: 1,
        key: "S-1".to_string(),
        kind: ItemKind::Task,
        title: "render the board".to_string(),
        description: Some("M1 read-only board".to_string()),
        acceptance: None,
        status: Status::Ready,
        priority: 2,
        points: Some(3),
        difficulty: None,
        sprint_id: None,
        workspace_id: None,
        pane_id: None,
        tab_id: None,
        agent_name: Some("claude".to_string()),
        blocked_by: None,
        labels: vec!["tui".to_string()],
        external_ref: None,
        created_at: "2026-12-10T00:00:00Z".to_string(),
        updated_at: "2026-12-10T00:00:00Z".to_string(),
        completed_at: None,
        archived_at: None,
        rank: 0,
        parent_id: None,
        due_on: None,
        estimate_minutes: None,
        spent_minutes: None,
        awaiting_agent_work: false,
        waiting: None,
        base_branch: None,
        goal_item: false,
        machine: None,
        always_worktree: false,
        branch: None,
    };

    BoardView {
        board_name: "demo".to_string(),
        items: vec![item],
        status: StatusText::verbatim("1 items"),
        herdr_version: "herdr 0.9.5".to_string(),
        ..BoardView::default()
    }
}

/// An agent that has been Waiting for Approval for 5 minutes, for an item in Review.
pub(super) fn waits(role: AgentRole) -> AgentWait {
    let since = Timestamp::now() - SignedDuration::from_mins(5);
    AgentWait {
        role,
        agent: Some(format!("{}-s-1", role.as_str())),
        since: since.to_string(),
        machine: None,
    }
}

/// The board of `main_machine`, 3 seconds after it was copied. All is well, and it is five
/// past two in the afternoon.
pub(super) fn show_joined(view: &mut BoardView, main_machine: &str) {
    let now = jiff::civil::date(2026, 12, 26).at(14, 5, 0, 0);
    let now = now
        .to_zoned_datetime(jiff::tz::TimeZone::system())
        .expect("a time");
    view.now = now.timestamp();
    let mut hub = HubLink::sample(view.now);
    // The first one of the sample is online.
    hub.machines[0].name = main_machine.to_string();
    view.joined = Some(JoinedView {
        main_machine: main_machine.to_string(),
        made_at: Some(view.now - SignedDuration::from_secs(3)),
        trouble: None,
        live: LiveStatus {
            state: LiveState::Connected,
            since: Some(view.now - SignedDuration::from_hours(1)),
            last_problem: None,
        },
        timer_runs: true,
        hub: Some(hub),
        may_change: MayChange::No,
    });
}

/// Have every item be in its status for `minutes`.
pub(super) fn let_pass(view: &mut BoardView, minutes: i64) {
    view.now = "2026-12-26T12:00:00Z".parse().expect("a time");
    let since: Timestamp = view.now - SignedDuration::from_mins(minutes);
    view.status_since = view.items.iter().map(|item| (item.id, since)).collect();
}

/// A Done item that was In Progress for `minutes`, completed at 12:00 UTC on 2026-12-26.
pub(super) fn cycle(minutes: i64) -> CycleTime {
    let finished: Timestamp = "2026-12-26T12:00:00Z".parse().expect("a time");
    CycleTime {
        started_at: finished - SignedDuration::from_mins(minutes),
        finished_at: finished,
    }
}

pub(super) fn auto_review(item_id: i64, step: AutoReviewStep) -> AutoReview {
    AutoReview {
        id: 1,
        item_id,
        step,
        requested_at: "2026-12-26T00:00:00Z".to_string(),
        commit: None,
        review_id: None,
        reason: None,
        stop_cause: None,
        note: None,
        opened_at: None,
        workspace_id: None,
        tab_id: Some("w9:t1".to_string()),
        quota_retried: false,
    }
}

pub(super) fn finished_review(state: ReviewState) -> ItemReview {
    ItemReview {
        id: 1,
        item_id: 1,
        reviewer_agent: "reviewer".to_string(),
        agent_kind: None,
        instead_of: None,
        reviewer_pane: None,
        reviewer_workspace: None,
        reviewer_tab: None,
        token: String::new(),
        base_ref: None,
        head_ref: None,
        commit: None,
        requested_at: "2026-12-10T00:00:00Z".to_string(),
        state,
        note: Some("missing tests".to_string()),
        finished_at: Some("2026-12-10T00:05:00Z".to_string()),
        dod: Vec::new(),
        criteria: Vec::new(),
    }
}

/// A review that found the first of two criteria met and the second one not.
/// Codex has used 93% of a window of its quota that is this long. Without the length, nothing is
/// known about its windows.
pub(super) fn shortage(minutes: Option<u32>) -> Shortage {
    Shortage {
        agent_kind: "codex".to_string(),
        used_up: false,
        used_percent: minutes.map(|_| 93),
        window_minutes: minutes,
        resets_at: minutes.map(|_| "2026-12-31T13:52:50Z".to_string()),
    }
}

pub(super) fn judged_review() -> ItemReview {
    let verdict = |text: &str, met: bool, note: Option<&str>| EntryVerdict {
        text: text.to_string(),
        met,
        note: note.map(str::to_string),
        checked_commit: None,
    };
    ItemReview {
        criteria: vec![
            verdict("are retried", true, None),
            verdict("are logged", false, Some("no size")),
        ],
        ..finished_review(ReviewState::Rejected)
    }
}

pub(super) fn check_round(state: CheckState, requested_at: &str) -> CheckRound {
    CheckRound {
        id: 1,
        item_id: 1,
        state,
        requested_at: requested_at.to_string(),
        opened_at: None,
        workspace_id: None,
        tab_id: None,
        commit: None,
        note: None,
        finished_at: None,
        ahead: None,
    }
}

pub(super) fn pending_finalize(item_id: i64) -> ItemFinalize {
    ItemFinalize {
        id: 1,
        item_id,
        agent: "finalize-s-1".to_string(),
        pane_id: None,
        workspace_id: None,
        tab_id: None,
        token: String::new(),
        base_ref: None,
        head_ref: None,
        worktree_path: None,
        source_checkout: None,
        requested_at: "2026-12-10T00:00:00Z".to_string(),
        briefed_at: None,
        state: FinalizeState::Pending,
        ahead: None,
        prepared_ahead: None,
        opened_at: None,
        due_at: None,
        chosen_agent: None,
        stopped_at: None,
        note: None,
        finished_at: None,
        reviewed_commit: None,
        accepted_commit: None,
        reports: 0,
        merge_commit: None,
    }
}

/// What an item changes, in 7 files.
pub(super) fn changes(added: u64, removed: u64) -> Changes {
    Changes {
        added,
        removed,
        files: 7,
        tips: Default::default(),
    }
}

/// The place of an item in the Merge Queue.
pub(super) fn queued_finalize(item_id: i64, ahead: u32) -> ItemFinalize {
    ItemFinalize {
        agent: String::new(),
        state: FinalizeState::Queued,
        ahead: Some(ahead),
        ..pending_finalize(item_id)
    }
}

/// The next item of the Merge Queue, which is Prepared Ahead on top of S-9.
pub(super) fn prepared_ahead(item_id: i64, state: AheadState) -> ItemFinalize {
    ItemFinalize {
        prepared_ahead: Some(Box::new(PreparedAhead {
            state,
            after: "S-9".to_string(),
            started_at: "2026-12-10T00:00:00Z".to_string(),
            agent: Some("finalize-s-1".to_string()),
            note: None,
        })),
        ..queued_finalize(item_id, 1)
    }
}

/// The place of an item in the Start Queue.
pub(super) fn queued_start(item_id: i64, waits_for: &[&str], ahead: u32) -> QueuedStart {
    QueuedStart {
        id: 7,
        item_id,
        state: StartState::Queued,
        agent: "codex".to_string(),
        agent_args: None,
        herdr_socket: String::new(),
        queued_at: "2026-12-10T00:00:00Z".to_string(),
        starting_since: None,
        due_at: None,
        waits_for: waits_for.iter().map(|key| key.to_string()).collect(),
        waits_for_merge: Vec::new(),
        ahead,
        destination: None,
        choice: None,
        awaits_work_from: None,
    }
}

/// The same if these items are Done, but not merged.
pub(super) fn queued_behind(unmerged: &[&str], queued: QueuedStart) -> QueuedStart {
    let unmerged = unmerged.iter().map(|key| UnmergedWork {
        item: key.to_string(),
        branch: format!("scrum/demo/{}", key.to_lowercase()),
        base_branch: "main".to_string(),
    });
    QueuedStart {
        waits_for_merge: unmerged.collect(),
        ..queued
    }
}

/// The same once its agent is being started.
pub(super) fn starting(item_id: i64) -> QueuedStart {
    QueuedStart {
        starting_since: Some("2026-12-10T00:05:00Z".to_string()),
        ..queued_start(item_id, &[], 0)
    }
}

/// The same for the other Machine `machine`, whether that `is_online` or not.
pub(super) fn queued_on(machine: &str, is_online: bool, queued: QueuedStart) -> QueuedStart {
    QueuedStart {
        destination: Some(Destination {
            machine: machine.to_string(),
            waits_until_online: !is_online,
            is_away: false,
        }),
        ..queued
    }
}

/// The same if the queue chooses the Machine, and would choose `now`.
pub(super) fn queued_anywhere(now: &str, queued: QueuedStart) -> QueuedStart {
    let choice = QueueChoice {
        now: Some(now.to_string()),
        ..QueueChoice::default()
    };
    QueuedStart {
        choice: Some(choice),
        ..queued
    }
}

/// The same if there is none that it could choose.
pub(super) fn queued_without(lack: Lack, queued: QueuedStart) -> QueuedStart {
    let choice = QueueChoice {
        waits_for: Some(lack),
        ..QueueChoice::default()
    };
    QueuedStart {
        choice: Some(choice),
        ..queued
    }
}

/// An item on its way to the Machine `machine`, where no agent has started yet.
pub(super) fn dispatch_to(machine: &str) -> Dispatch {
    Dispatch {
        id: "0b0e5c1a-0000-4000-8000-000000000001".to_string(),
        item_id: 1,
        machine_id: String::new(),
        machine: machine.to_string(),
        base: Base {
            branch: "main".to_string(),
            commit: String::new(),
        },
        dispatched_at: Timestamp::now() - SignedDuration::from_mins(1),
        started_at: None,
        reported_at: None,
        check: None,
    }
}

/// An item in the form that starts agents, which has not been in the queue before.
pub(super) fn planned(key: &str, queued: QueuedStart) -> PlannedStart {
    PlannedStart {
        key: key.to_string(),
        outcome: PlannedOutcome::Queued(queued),
    }
}

/// One that has.
pub(super) fn kept(key: &str, queued: QueuedStart) -> PlannedStart {
    PlannedStart {
        key: key.to_string(),
        outcome: PlannedOutcome::Kept(queued),
    }
}

/// X coordinate of `needle` in the rendered buffer, found by scanning rows.
pub(super) fn text_x(terminal: &Terminal<TestBackend>, needle: &str) -> u16 {
    let buffer = terminal.backend().buffer();
    let width = buffer.area.width as usize;
    for row in buffer.content().chunks(width) {
        let text: String = row.iter().map(|cell| cell.symbol()).collect();
        if let Some(byte_index) = text.find(needle) {
            return text[..byte_index].chars().count() as u16;
        }
    }
    panic!("{needle} was not rendered");
}

/// Whether `needle` appears in any buffer row in `[start_row, end_row)`.
pub(super) fn text_in_rows(
    terminal: &Terminal<TestBackend>,
    needle: &str,
    start_row: u16,
    end_row: u16,
) -> bool {
    let buffer = terminal.backend().buffer();
    let width = buffer.area.width as usize;
    buffer
        .content()
        .chunks(width)
        .enumerate()
        .filter(|(row, _)| {
            let row = *row as u16;
            (start_row..end_row).contains(&row)
        })
        .any(|(_, cells)| {
            let text: String = cells.iter().map(|cell| cell.symbol()).collect();
            text.contains(needle)
        })
}

pub(super) fn burndown_sprint() -> Sprint {
    Sprint {
        id: 1,
        board_id: 1,
        name: "sprint-1".to_string(),
        goal: None,
        starts_on: "2026-12-01".to_string(),
        ends_on: "2026-12-14".to_string(),
        state: SprintState::Active,
        velocity_points: None,
        created_at: "2026-12-01T00:00:00Z".to_string(),
        closed_at: None,
        requirements_path: None,
        capacity_points: Some(20),
        committed_points: None,
        goal_met: None,
        goal_note: None,
        goal_progress: None,
        cancel_reason: None,
        scope_added_points: None,
        scope_removed_points: None,
        review_held_at: None,
        retro_held_at: None,
    }
}

/// One from a Reviewer that nobody has decided about.
pub(super) fn follow_up(id: i64, item: &str, text: &str) -> FollowUp {
    FollowUp {
        id,
        item: item.to_string(),
        item_title: "上传".to_string(),
        text: text.to_string(),
        source: FollowUpSource::Reviewer,
        agent: Some("乙".to_string()),
        created_at: "2026-12-10T08:00:00Z".to_string(),
        state: FollowUpState::Open,
        filed_as: None,
        settled_at: None,
    }
}

/// Those of S-1 in every state and from everyone who can leave one.
pub(super) fn follow_ups() -> Vec<FollowUp> {
    vec![
        follow_up(1, "S-1", "重试没有上限"),
        FollowUp {
            source: FollowUpSource::Developer,
            state: FollowUpState::Filed,
            filed_as: Some("S-3".to_string()),
            ..follow_up(2, "S-1", "没有记录大小")
        },
        FollowUp {
            source: FollowUpSource::Developer,
            agent: None,
            state: FollowUpState::Dismissed,
            ..follow_up(3, "S-1", "可以再快一点")
        },
    ]
}

/// The Retrospective of the closed `s1`, which S-1 left while blocked.
pub(super) fn retro_view() -> RetroView {
    let mut store = Store::open_in_memory().expect("store");
    let board = store.get_or_create_board("demo", "Demo", None).unwrap();
    let sprint = store.start_sprint(board.id, "s1", 7, Some("ship")).unwrap();
    let new = NewItem {
        kind: ItemKind::Task,
        title: "stuck work".to_string(),
        description: None,
        acceptance: None,
        priority: 3,
        points: None,
        difficulty: None,
        labels: Vec::new(),
        external_ref: None,
        workspace_id: None,
        pane_id: None,
        tab_id: None,
        agent_name: None,
        due_on: None,
        estimate_minutes: None,
        spent_minutes: None,
        goal_item: false,
        machine: None,
    };
    let item = store.create_item(board.id, &new, Some(sprint.id)).unwrap();
    for status in [Status::Ready, Status::InProgress] {
        store.move_item(board.id, &item.key, status).unwrap();
    }
    store
        .block_item(board.id, &item.key, Some("no API key"), None)
        .unwrap();
    store.close_sprint_with_goal(board.id, None, None).unwrap();
    RetroView {
        retro: build_retro(&store, &board, &sprint).unwrap(),
        work: Default::default(),
        selected_action: 0,
        scroll: Default::default(),
        show_action: Default::default(),
        existing: None,
        asks_to_discard_notes: false,
        message: None,
    }
}

/// Entries that take several rows on a common screen: Chinese without a blank,
/// Chinese with English in it, and a path without a place to break.
pub(super) const LONG_ENTRIES: [&str; 3] = [
    "重试全部失败时，用户能看到失败原因和重试按钮，按钮在手机上也能点到，而且不会挡住其他内容，\
     也不会丢失已经填写的内容或者正在上传的其他文件",
    "运行 `cargo test --all-targets --locked` 时，src/tui/ui/dialogs.rs 里的测试都通过，\
     并且 CI 在 Rust 1.89 上也能编译，不出现新的 clippy 警告",
    "日志写到 /Users/someone/.herdr/worktrees/herdr-scrum/scrum-herdr-scrum-s-8/target/debug/deps/\
     integration-68da822b2f120921/very/long/path/to/the/file.log 里",
];

/// What `draw` puts on a screen, one string per column. The second half of a
/// wide character is empty.
pub(super) fn screen_cells(
    width: u16,
    height: u16,
    draw: impl FnOnce(&mut Frame<'_>),
) -> Vec<Vec<String>> {
    let mut terminal = Terminal::new(TestBackend::new(width, height)).expect("terminal");
    terminal.draw(draw).expect("draw");
    terminal_cells(&terminal)
}

/// All that `draw` puts into the frame, with the second halves of wide characters, which
/// the backend does not get.
pub(super) fn frame_buffer(screen: Rect, draw: impl FnOnce(&mut Frame<'_>)) -> Buffer {
    let backend = TestBackend::new(screen.width, screen.height);
    let mut terminal = Terminal::new(backend).expect("terminal");
    terminal.draw(draw).expect("draw").buffer.clone()
}

/// The cells with the background of what is selected.
pub(super) fn highlighted_cells(buffer: &Buffer) -> Vec<Position> {
    let is_highlighted = |at: &Position| buffer[*at].bg == selection_bg();
    buffer.area.positions().filter(is_highlighted).collect()
}

/// What the terminal shows after the frames drawn so far, as in [`screen_cells`].
/// It only got the cells that ratatui found to differ from one frame to the next.
pub(super) fn terminal_cells(terminal: &Terminal<TestBackend>) -> Vec<Vec<String>> {
    let buffer = terminal.backend().buffer();
    let Rect { width, height, .. } = buffer.area;
    let row = |y: u16| {
        let mut covered = 0;
        let cell = |x: u16| {
            if covered > 0 {
                covered -= 1;
                return String::new();
            }
            let symbol = buffer[(x, y)].symbol();
            covered = Span::raw(symbol).width().saturating_sub(1);
            symbol.to_string()
        };
        (0..width).map(cell).collect()
    };
    (0..height).map(row).collect()
}

/// The rows of the entry marked `mark` inside a frame: its text, and the note
/// below it. Only rows aligned with the text behind the mark belong to it.
pub(super) fn entry_rows(cells: &[Vec<String>], mark: &str) -> (Vec<String>, Vec<String>) {
    let starts = |row: &[String]| (0..row.len()).find(|x| row[*x..].concat().starts_with(mark));
    let (y, x) = cells
        .iter()
        .enumerate()
        .find_map(|(y, row)| Some((y, starts(row)?)))
        .unwrap_or_else(|| panic!("no {mark}"));
    let text_at = x + mark.len();
    let until_frame = |row: &[String]| -> String {
        let text = row.iter().take_while(|cell| *cell != "│").cloned();
        text.collect::<String>().trim_end().to_string()
    };
    let mut text = vec![until_frame(&cells[y][text_at..])];
    let mut note = Vec::new();
    for row in &cells[y + 1..] {
        let aligned = row[x..text_at].iter().all(|cell| cell == " ") && row[text_at] != " ";
        if !aligned {
            break;
        }
        if row[text_at] == "│" {
            assert_eq!(row[text_at + 1], " ");
            note.push(until_frame(&row[text_at + 2..]));
        } else {
            text.push(until_frame(&row[text_at..]));
        }
    }
    (text, note)
}

/// Check that `rows` hold all of `text`, in order, and use the room they have.
pub(super) fn assert_wrapped(rows: &[String], text: &str) {
    let bare = |text: &str| text.split_whitespace().collect::<String>();
    assert_eq!(bare(&rows.concat()), bare(text), "{rows:#?}");
    assert!(rows.len() > 1, "{rows:#?}");
    let width = |row: &String| Span::raw(row).width();
    let widest = rows.iter().map(width).max().unwrap_or_default();
    for row in &rows[..rows.len() - 1] {
        // At most the longest word that the row could not take is missing.
        assert!(width(row) + 24 > widest, "{rows:#?}");
    }
}

/// How it goes with the copy of a board of `main_machine`.
pub(super) fn joined_overview(
    main_machine: &str,
    made_at: Option<Timestamp>,
    trouble: Option<String>,
) -> JoinedOverview {
    let joined = JoinedBoard {
        board_id: 1,
        hub_id: "b_1".to_string(),
        slug: "demo".to_string(),
        main_machine_id: "m_1".to_string(),
        main_machine: main_machine.to_string(),
    };
    JoinedOverview {
        joined,
        main_alias: None,
        made_at,
        trouble,
    }
}

/// A board with an active sprint, open if it is the first one.
pub(super) fn listed_board(id: i64, name: &str) -> ListedBoard {
    let board = Board {
        id,
        slug: format!("board-{id}"),
        name: name.to_string(),
        repo_root: None,
        workspace_id: None,
        created_at: "2026-12-10T00:00:00Z".to_string(),
        archived_at: None,
    };
    let sprint = Sprint {
        board_id: id,
        name: "第1期".to_string(),
        ..burndown_sprint()
    };
    let progress = SprintProgress::Points { done: 3, total: 8 };
    ListedBoard {
        overview: BoardOverview {
            board,
            sprint: Some((sprint, progress)),
            in_progress: 2,
            blocked: 1,
            your_turns: Default::default(),
            shared: None,
            joined: None,
        },
        label: name.to_string(),
        is_open: id == 1,
        pending: Default::default(),
        has_report: false,
    }
}
