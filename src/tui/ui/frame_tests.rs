//! Draws every overlay and the panels of the board full of Chinese text, at the usual
//! widths of a terminal. A character that is drawn one column too far covers the frame.

use std::cell::Cell;

use crossterm::event::{KeyCode, KeyModifiers};

use super::details::draw_details;
use super::i18n::{Locale, TEST_LOCALE};
use super::modal_hints::tests::{MODALS, open, unpushed};
use super::test_support::*;
use super::{StatusText, draw, draw_modal};
use crate::domain::{
    AutoReviewStep, BlockedBy, CheckRound, CheckState, Completion, DodCheckResult, DodItem,
    DodStatus, Enforce, EventKind, FinalizeState, FollowUp, FollowUpState, GoalProgress, Item,
    ItemEvent, ItemFinalize, ItemKind, ItemReview, Message, ReviewState, ScrumEvent, Sprint,
    SprintProgress, Status, StopCause,
};
use crate::service::increment::{ExcludedEntry, FeedbackEntry, IncrementEntry, UnfinishedEntry};
use crate::service::push::PushPlan;
use crate::service::retro::ProposedAction;
use crate::service::standup::{Block, StandupGoal};
use crate::service::{Recipient, Round, StandupItem, parse_plan};
use crate::tui::app::test_support::test_app;
use crate::tui::app::{BoardView, ChatRole, Modal, PushShows, ReworkField, SwimlaneGroup};

/// With blanks and narrow characters in it, so that the wide ones start at even and at
/// odd columns.
const TEXT: &str = "弹窗的右边框 在中文内容多时保持完整，3 个汉字落在行尾 也不会盖住它；\
     长行 a 折行后与第一行对齐，用户 能一直滚动到最后一行，不多 也不少，每个宽度 1 样";

/// The end of the last text of an overlay. Its last character is nowhere in [`TEXT`].
const END: &str = "到此为止";

/// [`TEXT`] from another character on. Many overlays have the same width in every
/// window, so nothing but their text can move a character to the end of a line.
fn text_from(start: usize) -> String {
    let characters = TEXT.chars().count();
    let text = TEXT.chars().cycle().skip(start % characters);
    text.take(characters).collect()
}

fn some(text: &str) -> Option<String> {
    Some(text.to_string())
}

fn list(text: &str) -> String {
    format!("- {text}\n  - {text}\n- {text}")
}

fn dod(text: &str) -> DodStatus {
    let entry = |text: String| DodItem {
        text,
        check: some("make"),
    };
    let failed = DodCheckResult {
        text: text.repeat(2),
        command: text.repeat(2),
        passed: false,
        exit_code: Some(2),
        output: text.repeat(2),
        commit: None,
        machine: None,
    };
    let entries = [entry(text.repeat(2)), entry(text.to_string())];
    let run = ("2026-12-10 08:00", &[failed][..]);
    DodStatus::build(&entries, Enforce::default(), &[], Some(run))
}

fn sprint(text: &str) -> Sprint {
    Sprint {
        name: text.to_string(),
        goal: some(text),
        goal_note: some(text),
        ..burndown_sprint()
    }
}

fn event(note: &str) -> ItemEvent {
    ItemEvent {
        id: 1,
        item_id: 1,
        at: "2026-12-10T00:01:00Z".to_string(),
        kind: EventKind::Blocked.to_string(),
        from_status: Some(Status::InProgress),
        to_status: Some(Status::Blocked),
        note: some(note),
        edit: None,
        extra_changes: None,
        from_machine: None,
        rework: None,
    }
}

/// An item with a long text in every field, and everything that can be known about it.
fn board(text: &str) -> BoardView {
    let mut view = sample_view();
    let item = Item {
        title: text.to_string(),
        description: Some(list(text)),
        acceptance: Some(list(text)),
        sprint_id: Some(1),
        workspace_id: some("1"),
        pane_id: some("1:3"),
        tab_id: some("1:2"),
        agent_name: some(text),
        labels: vec![text.to_string(), text.to_string()],
        external_ref: some(text),
        base_branch: some(text),
        due_on: some("2026-12-01"),
        goal_item: true,
        ..view.items.remove(0)
    };
    view.items = Vec::from(Status::BOARD.map(|status| {
        let id = status as i64 + 1;
        let key = format!("S-{id}");
        let item = item.clone();
        Item {
            id,
            key,
            status,
            ..item
        }
    }));
    view.board_name = text.to_string();
    view.product_goal = some(text);
    view.sprint = Some(sprint(text));
    view.sprints = vec![sprint(text)];
    view.selected_col = 1;
    view.show_details = true;
    let id = view.selected_item().expect("an item").id;

    let summary = text.repeat(2);
    let (event_id, at) = (9, String::new());
    let reported = Completion::Reported {
        event_id,
        at,
        summary,
    };
    view.completions.insert(id, reported);
    let note = Some(text.repeat(2));
    let review = ItemReview {
        reviewer_agent: text.to_string(),
        agent_kind: None,
        instead_of: None,
        note: note.clone(),
        ..finished_review(ReviewState::Approved)
    };
    view.reviews.insert(id, review);
    let finalize = ItemFinalize {
        agent: text.to_string(),
        state: FinalizeState::Failed,
        note: note.clone(),
        ..pending_finalize(id)
    };
    view.finalizes.insert(id, finalize);
    let mut stopped = auto_review(id, AutoReviewStep::Stopped);
    stopped.stop_cause = Some(StopCause::Failed);
    stopped.note = note;
    view.auto_reviews.insert(id, stopped);
    let checks = CheckRound {
        id: 1,
        item_id: id,
        state: CheckState::Failed,
        requested_at: String::new(),
        opened_at: None,
        workspace_id: None,
        tab_id: None,
        commit: None,
        note: some(text),
        finished_at: None,
        ahead: None,
    };
    view.checks.insert(id, checks);
    view.dod.insert(id, dod(text));
    let problem = Message::new("{} open dependencies", [text.to_string()]);
    view.not_ready.insert(id, vec![problem]);
    view.events.insert(id, vec![event(text)]);
    let key = format!("S-{id}");
    let found = FollowUp {
        agent: some(text),
        ..follow_up(1, &key, &list(text))
    };
    let origin = FollowUp {
        state: FollowUpState::Filed,
        filed_as: Some(key),
        ..follow_up(2, "S-1", text)
    };
    view.follow_ups = vec![found, origin];
    view
}

fn standup_item(text: &str, end: &str) -> StandupItem {
    StandupItem {
        key: "S-1".to_string(),
        title: text.to_string(),
        status: Status::Blocked,
        points: Some(3),
        agent: some("甲"),
        agent_status: some("working"),
        machine: None,
        note: Some(Block {
            by: Some(BlockedBy::Human),
            hours: Some(5),
            reason: Some(format!("{text}{end}")),
        }),
    }
}

/// `modal` with a long text wherever a human or an agent can have written one. The
/// text that comes last ends in [`END`].
fn full(modal: Modal, text: &str) -> BoardView {
    let mut view = board(text);
    open(&mut view, modal);
    let last = format!("{}{END}", text.repeat(2));
    if let Some(preview) = &mut view.planner_preview {
        let mut plan = parse_plan(r#"{"days":7,"items":[{"title":"一"}]}"#, 7).expect("plan");
        plan.goal = some(text);
        let first = plan.items.remove(0);
        plan.items = vec![first; 9];
        for item in &mut plan.items {
            item.title = last.clone();
            item.existing_key = some("S-2");
        }
        preview.plan = plan;
    }
    for role in [
        ChatRole::User,
        ChatRole::Info,
        ChatRole::Error,
        ChatRole::Assistant,
    ] {
        view.planner.say(role, format!("{}\n{last}", list(text)));
    }
    view.planner.input = text.repeat(2);
    if let Some(dialog) = &mut view.away {
        let there = dialog.plan.unfinished.remove(0);
        dialog.plan.unfinished = vec![there; 30];
    }
    if let Some(dialog) = &mut view.push_dialog {
        let mut unpushed = unpushed(30);
        for item in &mut unpushed.items {
            item.title = text.to_string();
        }
        let plan = PushPlan::sample(text, unpushed);
        dialog.shows = PushShows::Plan(Box::new(plan));
    }
    if let Some(burndown) = &mut view.burndown {
        burndown.sprint = sprint(text);
        // What it says then is wrapped.
        burndown.snapshots.clear();
    }
    if let Some(cfd) = &mut view.cfd {
        cfd.sprint = sprint(text);
        cfd.points.clear();
    }
    if let Some(swimlane) = &mut view.swimlane {
        swimlane.group_by = SwimlaneGroup::Label;
        swimlane.filter = text.to_string();
    }
    if let Some(shown) = &mut view.sprint_review {
        let review = &mut shown.review;
        review.sprint = sprint(text);
        review.product_goal = some(text);
        review.goal_progress = GoalProgress { done: 1, total: 2 };
        let entry = IncrementEntry {
            key: "S-1".to_string(),
            title: text.to_string(),
            kind: ItemKind::Story,
            points: Some(3),
            goal_item: true,
            completed_at: None,
            branch: some(text),
            merge_commit: some("1234567"),
            dod: dod(text),
        };
        review.increment = vec![entry.clone()];
        review.excluded = vec![ExcludedEntry {
            entry,
            reason: Message::new("Definition of Done not met: {}", [text.to_string()]),
        }];
        review.unfinished = vec![UnfinishedEntry {
            key: "S-2".to_string(),
            title: text.to_string(),
            status: Status::Review,
            points: Some(2),
        }];
        review.feedback = vec![FeedbackEntry {
            key: "S-3".to_string(),
            title: text.repeat(2),
            status: Status::Backlog,
        }];
        let mut follow_up = view.follow_ups[0].clone();
        follow_up.agent = some(END);
        review.follow_ups = vec![follow_up];
    }
    if let Some(shown) = &mut view.retro {
        shown.retro.sprint = sprint(text);
        let notes = &mut shown.work.notes;
        (notes.went_well, notes.to_improve) = (list(text), text.repeat(2));
        let action = |selected| ProposedAction {
            text: last.clone(),
            selected,
        };
        notes.actions = vec![action(true), action(false)];
    }
    if view.follow_up_list.is_some() {
        view.follow_ups = (1..=9).map(|id| follow_up(id, "S-1", text)).collect();
        view.follow_ups[8].item_title = last.clone();
    }
    if let Some(standup) = &mut view.standup {
        let report = &mut standup.report;
        report.sprint_goal = Some(StandupGoal {
            sprint: text.to_string(),
            goal: some(text),
            done: 1,
            total: 2,
            open: vec![standup_item(text, "")],
        });
        report.yesterday = vec![standup_item(text, "")];
        report.today = vec![standup_item(text, ""), standup_item(text, "")];
        report.blockers = vec![standup_item(text, END)];
    }
    if let Some(detail) = &mut view.item_detail {
        detail.item = view.items[1].clone();
        detail.events = vec![event(text), event(&last)];
    }
    if view.pending_done.is_some() {
        view.pending_done = some(&view.items[1].key);
        // It ends in the criteria then.
        view.dod.clear();
        view.items[1].acceptance = Some(format!("{}\n- {last}", list(text).repeat(2)));
    }
    if let Some(dialog) = &mut view.round_dialog {
        dialog.item_key = view.items[1].key.clone();
        dialog.round = Round::Merge(ItemFinalize {
            agent: text.repeat(2),
            ..pending_finalize(1)
        });
        dialog.confirms = true;
    }
    if let Some(preview) = &mut view.prompt_preview {
        preview.text = format!("{}\n{last}", list(text).repeat(3));
    }
    if let Some(form) = &mut view.new_item {
        form.title = text.repeat(2);
        form.labels = text.repeat(2);
        form.description = list(text);
        form.acceptance = list(text);
    }
    if let Some(text_box) = &mut view.text_box {
        text_box.paste(&format!("{}\n{last}", list(text)));
    }
    if let Some(form) = &mut view.start_form {
        form.agent_kind = text.repeat(2);
    }
    if let Some(form) = &mut view.link_form {
        form.workspace = text.repeat(2);
        form.agent = text.repeat(2);
    }
    if let Some(form) = &mut view.rework_form {
        form.text = format!("{}\n{last}", list(text).repeat(2));
        form.recipient = Recipient::Linked(text.to_string());
    }
    if let Some(form) = &mut view.prompt_form {
        form.text = list(text);
    }
    if let Some(form) = &mut view.note_form {
        form.text = list(text);
    }
    if let Some(form) = &mut view.rename_form {
        form.text = text.repeat(2);
    }
    if let Some(form) = &mut view.sprint_form {
        form.goal = text.repeat(2);
    }
    if let Some(form) = &mut view.sprint_edit_form {
        (form.name, form.goal) = (text.repeat(2), text.repeat(2));
    }
    for board in &mut view.boards {
        board.label = text.to_string();
        board.overview.sprint = Some((sprint(text), SprintProgress::Items { done: 1, total: 9 }));
        board.overview.your_turns = ["S-1".to_string()].into();
    }
    if let Some(preview) = &mut view.pending_close_sprint {
        preview.name = text.to_string();
        preview.goal = Some(text.repeat(2));
    }
    if let Some(pending) = &mut view.pending_unplan {
        pending.sprint = sprint(text);
    }
    if let Some(picker) = &mut view.dependency_picker {
        picker.items = vec![view.items.clone(); 8].concat();
        picker.filter = text.chars().take(1).collect();
        picker.selected = 9;
        picker.message = Some((StatusText::verbatim(text), true));
    }
    if let Some(prompt) = &mut view.event_prompt {
        prompt.sprint = sprint(text);
        prompt.event = ScrumEvent::Retrospective;
        prompt.wrote = some(text);
    }
    view
}

/// Where one of `symbols` is on the screen, from the top left on.
fn positions(cells: &[Vec<String>], symbols: [&str; 2]) -> Vec<(usize, usize)> {
    let mut found = Vec::new();
    for (y, row) in cells.iter().enumerate() {
        let here = row.iter().enumerate();
        let here = here.filter(|(_, cell)| symbols.contains(&cell.as_str()));
        found.extend(here.map(|(x, _)| (x, y)));
    }
    found
}

/// Checks both sides and all corners of every frame on the screen.
fn assert_framed(cells: &[Vec<String>], place: &str) {
    let rows: Vec<String> = cells.iter().map(|row| row.concat()).collect();
    let picture = rows.join("\n");
    let upper_left = positions(cells, ["╭", "┌"]);
    assert!(!upper_left.is_empty(), "{place}: no frame");
    let lower_right = positions(cells, ["╯", "┘"]);
    for (left, top) in upper_left {
        let place = format!("{place}, frame at column {left}, row {top}");
        // The first cell below that is not a side has to be the corner.
        let mut below = (top + 1..cells.len()).filter(|y| cells[*y][left] != "│");
        let bottom = below.next().expect("a lower side");
        let corner = cells[bottom][left].as_str();
        assert!(["╰", "└"].contains(&corner), "{place}: left\n{picture}");
        let mut corners = lower_right
            .iter()
            .filter(|(x, y)| *x > left && *y == bottom);
        let (right, _) = *corners.next().expect("a corner");
        for row in &cells[top + 1..bottom] {
            assert_eq!(row[right], "│", "{place}: right\n{picture}");
        }
        let corner = cells[top][right].as_str();
        assert!(["╮", "┐"].contains(&corner), "{place}: top\n{picture}");
    }
}

/// The usual widths of a terminal, and a text for each.
fn widths() -> impl Iterator<Item = (u16, String)> {
    (80..=140).map(|width| (width, text_from(usize::from(width))))
}

#[test]
fn every_overlay_keeps_its_frame_around_chinese_text() {
    TEST_LOCALE.set(Some(Locale::Zh));
    for (width, text) in widths() {
        for modal in MODALS {
            let mut view = full(modal, &text);
            // A form has the question on its frame then.
            for asks in [false, true] {
                if asks && !view.has_unsaved_input() {
                    continue;
                }
                view.asks_to_discard = asks;
                let cells = screen_cells(width, 40, |frame| {
                    draw_modal(frame, &view, modal, frame.area());
                });
                assert_framed(&cells, &format!("{modal:?}, {width} columns, {asks}"));
            }
        }
    }
}

#[test]
fn the_board_and_its_panel_keep_their_frames_around_chinese_text() {
    TEST_LOCALE.set(Some(Locale::Zh));
    for (width, text) in widths() {
        let view = board(&text);
        let cells = screen_cells(width, 40, |frame| draw(frame, &view));
        assert_framed(&cells, &format!("board, {width} columns"));
        // As if the panel were high enough for all that is in it.
        let cells = screen_cells(width, 200, |frame| draw_details(frame, &view, frame.area()));
        assert_framed(&cells, &format!("details, {width} columns"));
    }
}

/// How far the text of `modal` is scrolled: down from the top, but in the planner up
/// from the end.
fn scroll_of(view: &BoardView, modal: Modal) -> &Cell<u16> {
    let scroll = match modal {
        Modal::Planner => Some(&view.planner.scroll_back),
        Modal::PlannerPreview => view.planner_preview.as_ref().map(|it| &it.scroll),
        Modal::Help => Some(&view.help_scroll),
        Modal::SprintReview => view.sprint_review.as_ref().map(|it| &it.scroll),
        Modal::Retro => view.retro.as_ref().map(|it| &it.scroll),
        Modal::FollowUps => view.follow_up_list.as_ref().map(|it| &it.scroll),
        Modal::Standup => view.standup.as_ref().map(|it| &it.scroll),
        Modal::ItemDetail => view.item_detail.as_ref().map(|it| &it.scroll),
        Modal::PendingDone => Some(&view.done_scroll),
        Modal::PromptPreview => view.prompt_preview.as_ref().map(|it| &it.scroll),
        Modal::ReworkForm => view.rework_form.as_ref().map(|it| &it.scroll),
        Modal::Away => view.away.as_ref().map(|it| &it.scroll),
        Modal::Push => view.push_dialog.as_ref().map(|it| &it.scroll),
        _ => None,
    };
    scroll.unwrap_or_else(|| panic!("{modal:?} does not scroll"))
}

/// Checks that the last text in the frame ends with `end`, and has `below` rows without
/// text under it, the frame included.
fn assert_at_the_end(cells: &[Vec<String>], end: &str, below: usize, place: &str) {
    // The outermost frame is the first to begin and the last to end.
    let (left, _) = positions(cells, ["╭", "┌"])[0];
    let lower_right = positions(cells, ["╯", "┘"]);
    let (right, bottom) = *lower_right.last().expect("a frame");
    let row = cells[bottom - below][left + 1..right].concat();
    let last = end.chars().last().expect("an end");
    assert!(row.trim_end().ends_with(last), "{place}: {row}");
}

#[test]
fn overlays_scroll_to_the_last_line_of_chinese_text_and_no_further() {
    TEST_LOCALE.set(Some(Locale::Zh));
    for (width, text) in widths() {
        for (modal, end, below) in [
            (Modal::PlannerPreview, END, 1),
            // A blank line and the input.
            (Modal::Planner, END, 5),
            // A line for messages, as in the next three.
            (Modal::SprintReview, END, 2),
            (Modal::Retro, END, 2),
            (Modal::FollowUps, END, 2),
            // And a blank line behind the last section.
            (Modal::Standup, END, 3),
            (Modal::ItemDetail, END, 1),
            (Modal::PendingDone, END, 1),
            (Modal::PromptPreview, END, 1),
            // A blank line and the button.
            (Modal::ReworkForm, END, 3),
            (Modal::Away, "工作项。", 1),
            // A blank line and the buttons.
            (Modal::Push, "完成", 3),
        ] {
            let mut view = full(modal, &text);
            view.planner.input.clear();
            if let Some(form) = &mut view.rework_form {
                form.field = ReworkField::Send;
            }
            if modal != Modal::Planner {
                scroll_of(&view, modal).set(u16::MAX);
            }
            let place = format!("{modal:?}, {width} columns");
            let cells = screen_cells(width, 24, |frame| {
                let scrolls = draw_modal(frame, &view, modal, frame.area());
                assert!(scrolls, "{place}");
            });
            assert_at_the_end(&cells, end, below, &place);
        }

        let view = board(&text);
        view.details_scroll.set(u16::MAX);
        let cells = screen_cells(width, 12, |frame| draw_details(frame, &view, frame.area()));
        let place = format!("details, {width} columns");
        assert_at_the_end(&cells, &view.herdr_version, 1, &place);
    }
}

/// Press the keys as the board does, which draws a frame after each of them. At an end
/// of the text, further keys must not add up: the first one back has to move it.
#[test]
fn the_first_key_back_moves_the_text_after_any_number_past_its_end() {
    use KeyCode::{Down, End, PageDown, PageUp, Up};
    TEST_LOCALE.set(Some(Locale::Zh));
    // The keys on to the end and back from there with the lines that they scroll, and
    // whether End works. `None` stands for the panel with the details.
    let (by_3, by_1_and_10) = ([(Up, 3), (PageUp, 3)], [(Up, 1), (PageUp, 10)]);
    for (modal, on, back, end) in [
        (Some(Modal::PlannerPreview), PageDown, by_3, false),
        (
            Some(Modal::Planner),
            PageUp,
            [(Down, 3), (PageDown, 3)],
            false,
        ),
        (Some(Modal::Help), PageDown, by_1_and_10, true),
        (Some(Modal::SprintReview), PageDown, by_3, false),
        (Some(Modal::Retro), PageDown, [(Up, 3), (PageUp, 10)], true),
        // Up and Down choose there.
        (Some(Modal::FollowUps), PageDown, [(PageUp, 10); 2], false),
        (Some(Modal::Standup), PageDown, by_3, false),
        (Some(Modal::ItemDetail), PageDown, by_1_and_10, true),
        (Some(Modal::PendingDone), PageDown, by_1_and_10, false),
        (Some(Modal::PromptPreview), PageDown, by_3, false),
        (Some(Modal::ReworkForm), PageDown, by_1_and_10, false),
        (Some(Modal::Away), PageDown, by_1_and_10, false),
        // A page is as high as the window: one of 24 lines has room for 19.
        (Some(Modal::Push), PageDown, [(Up, 1), (PageUp, 18)], true),
        (None, PageDown, [(KeyCode::Char('K'), 3), (PageUp, 3)], true),
    ] {
        for width in [80, 97, 140] {
            let text = text_from(usize::from(width));
            let mut app = test_app();
            app.view = modal.map_or_else(|| board(&text), |modal| full(modal, &text));
            app.view.clamp_details_scroll();
            // The position that is stored after a key and its frame, and the frame.
            let mut press = |code| {
                app.handle_key(code, KeyModifiers::NONE);
                let screen = screen_cells(width, 24, |frame| draw(frame, &app.view));
                let scroll = modal.map(|modal| scroll_of(&app.view, modal));
                (scroll.unwrap_or(&app.view.details_scroll).get(), screen)
            };
            let place = format!("{modal:?}, {width} columns");

            let mut last = press(on);
            assert!(last.0 > 0, "{place}: it does not scroll");
            loop {
                let next = press(on);
                if next.0 == last.0 {
                    break;
                }
                assert!(next.0 < 1000, "{place}: {} is past the end", next.0);
                last = next;
            }
            let keys = [on].into_iter().chain(end.then_some(End));
            for (past, (key, lines)) in keys.flat_map(|past| back.map(|back| (past, back))) {
                let place = format!("{place}: {past:?}, then {key:?}");
                for _ in 0..5 {
                    assert!(press(past) == last, "{place}: the end is not kept");
                }
                let (scroll, screen) = press(key);
                assert_eq!(scroll, last.0.saturating_sub(lines), "{place}");
                assert!(screen != last.1, "{place}: nothing moved");
            }
        }
    }
}
