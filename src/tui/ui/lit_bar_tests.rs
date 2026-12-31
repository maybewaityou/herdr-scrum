//! The light that moves over the progress bars of the cards that somebody is at work on, frame by
//! frame at given times. What it looks like is up to `theme`.

use std::collections::BTreeSet;
use std::time::Duration;

use jiff::{SignedDuration, Timestamp};
use ratatui::backend::{Backend, CrosstermBackend};
use ratatui::buffer::{Buffer, Cell};
use ratatui::crossterm::style::force_color_output;
use ratatui::layout::Rect;

use super::board::light_at;
use super::draw;
use super::test_support::{
    auto_review, check_round, dispatch_to, finished_review, frame_buffer, pending_finalize,
    prepared_ahead, queued_finalize, queued_start, sample_view, show_joined, waits,
};
use super::theme::{
    bar_color, bar_rest, in_16_colors, in_every_theme, landed_bg, priority_color, selection_bg,
    without_shades,
};
use crate::domain::dispatch::Dispatch;
use crate::domain::{
    AGENT_CHECKING, AGENT_QUEUED, AgentRole, AheadState, AutoReviewStep, CheckRound, CheckState,
    Completion, CurrentRework, HubLink, HubStop, Item, OpenCheck, ReviewStages, ReviewState,
    Rework, ReworkBy, ReworkKind, StageState, Status, Steps,
};
use crate::service::joined_boards::CopyTrouble;
use crate::service::live_connection::LiveState;
use crate::tui::app::{BoardView, Modal, SpawnKind};
use crate::tui::ui::modal_hints::tests::{MODALS, opened};

/// Six columns of 30 cells each.
const SCREEN: Rect = Rect::new(0, 0, 180, 40);
/// How long the light is on its way over a bar.
const ROUND: i64 = 2000;

fn at(ms: i64) -> Timestamp {
    let start: Timestamp = "2026-12-31T12:00:00Z".parse().expect("a time");
    start + SignedDuration::from_millis(ms)
}

/// S-1 in `status`, with four of six steps done, and nobody at work on it.
fn board(status: Status) -> BoardView {
    let mut view = sample_view();
    view.items[0].status = status;
    view.animations = true;
    view.now = at(0);
    view.steps.insert(1, Steps { done: 4, total: 6 });
    view
}

fn with_agent(status: Status, agent: &str) -> BoardView {
    let mut view = board(status);
    view.agent_status.insert(1, agent.to_string());
    view
}

/// The text colours that a terminal gets for `cells`, such as `38;5;215` for one of its palette.
fn colors_sent(cells: Vec<(u16, u16, &Cell)>) -> BTreeSet<String> {
    // Otherwise `NO_COLOR` decides, if whoever runs the tests has set it.
    force_color_output(true);
    let mut output = Vec::new();
    let written = CrosstermBackend::new(&mut output).draw(cells.into_iter());
    written.expect("written");
    let output = String::from_utf8(output).expect("text");
    let codes = output.split("\x1b[").filter_map(|it| it.split_once('m'));
    let codes = codes.filter(|(code, _)| code.starts_with("38;"));
    codes
        .map(|(code, _)| code.split(';').take(3).collect::<Vec<_>>().join(";"))
        .collect()
}

/// The agent of S-1 works in In Progress.
fn working() -> BoardView {
    with_agent(Status::InProgress, "working")
}

/// S-1 is dispatched to `machine`, whose agent is `agent` as it said last. This computer is `mini`.
fn elsewhere(machine: &str, status: Status, agent: &str) -> BoardView {
    let mut view = with_agent(status, agent);
    view.items[0].machine = Some(machine.to_string());
    view.hub = Some(HubLink::sample(view.now));
    let dispatch = Dispatch {
        started_at: Some(view.now),
        ..dispatch_to(machine)
    };
    view.dispatches.insert(1, dispatch);
    view
}

fn checks(state: CheckState, ahead: Option<u32>) -> CheckRound {
    CheckRound {
        ahead,
        ..check_round(state, "2026-12-31T11:59:00Z")
    }
}

fn drawn(view: &BoardView, screen: Rect) -> Buffer {
    frame_buffer(screen, |frame| draw(frame, view))
}

/// How the bars look in the frames of one round, and `false` if they always look the same. The
/// board must want more frames exactly if they differ, and nothing else may ever change.
#[track_caller]
fn moves_on(view: &mut BoardView, screen: Rect) -> bool {
    let start = view.now;
    let first = drawn(view, screen);
    let wants_frames = view.next_frame(start).is_some();
    let mut has_changed = false;
    for ms in (100..=ROUND).step_by(100) {
        assert_eq!(
            view.advance_to(start + SignedDuration::from_millis(ms)),
            wants_frames,
            "{ms} ms"
        );
        let next = drawn(view, screen);
        for (x, y, cell) in first.diff(&next) {
            let symbol = first[(x, y)].symbol();
            assert!(["━", "─"].contains(&symbol), "{ms} ms: {symbol}");
            assert_eq!(cell.symbol(), symbol, "{ms} ms");
            has_changed = true;
        }
    }
    view.now = start;
    assert_eq!(has_changed, wants_frames);
    has_changed
}

#[track_caller]
fn moves(mut view: BoardView) -> bool {
    moves_on(&mut view, SCREEN)
}

/// Where the bar of the only card is.
fn bar(buffer: &Buffer) -> Vec<(u16, u16)> {
    let is_bar = |at: &(u16, u16)| ["━", "─"].contains(&buffer[*at].symbol());
    // The frame of a column consists of the same lines, but its corners do not.
    let rows = buffer.area.rows().filter(|row| {
        let is_frame = |x| ["┌", "└", "╭", "╰"].contains(&buffer[(x, row.y)].symbol());
        !(row.left()..row.right()).any(is_frame)
    });
    let cells = rows.flat_map(|row| (row.left()..row.right()).map(move |x| (x, row.y)));
    cells.filter(is_bar).collect()
}

/// The cells that `after` has other than `before`.
fn changed(before: &Buffer, after: &Buffer) -> Vec<(u16, u16)> {
    let diff = before.diff(after).into_iter();
    diff.map(|(x, y, _)| (x, y)).collect()
}

#[test]
fn the_light_moves_while_somebody_is_at_work() {
    assert!(moves(working()));
    assert!(moves(with_agent(Status::InProgress, AGENT_CHECKING)));
    assert!(moves(with_agent(Status::Review, "working")));
    for status in [Status::InProgress, Status::Review] {
        for state in [CheckState::Pending, CheckState::Running] {
            let mut view = with_agent(status, "idle");
            view.checks.insert(1, checks(state, None));
            assert!(moves(view), "{status}, {state:?}");
        }
    }

    let review = || with_agent(Status::Review, "idle");
    let mut view = review();
    let pending = finished_review(ReviewState::Pending);
    view.reviews.insert(1, pending);
    assert!(moves(view), "reviewing");
    let mut view = review();
    view.finalizes.insert(1, pending_finalize(1));
    assert!(moves(view), "finalizing");
    // Its turn has come.
    let mut view = review();
    let mut starting = queued_finalize(1, 0);
    starting.opened_at = Some("2026-12-31T11:59:00Z".to_string());
    view.finalizes.insert(1, starting);
    assert!(moves(view), "starting a Finalizer");
    for kind in [SpawnKind::Review, SpawnKind::Finalize] {
        let mut view = review();
        view.pending.insert("S-1".to_string(), kind.into());
        assert!(moves(view), "{}", kind.label());
    }
    for step in AutoReviewStep::ALL {
        let mut view = review();
        view.auto_reviews.insert(1, auto_review(1, step));
        let says_so = view.auto_review(&view.items[0]).is_some();
        let expected = says_so && step != AutoReviewStep::Stopped;
        assert_eq!(moves(view), expected, "{step:?}");
    }
}

#[test]
fn a_return_line_does_not_start_the_light() {
    let returned = |agent| {
        let mut view = with_agent(Status::InProgress, agent);
        view.reworks.insert(
            1,
            CurrentRework {
                latest: Rework {
                    at: "2026-12-31T11:59:00Z".to_string(),
                    by: ReworkBy::AutomaticReview,
                    kind: Some(ReworkKind::Review),
                    agent_kind: Some("claude".to_string()),
                    reason: "no tests".to_string(),
                },
                count: 1,
            },
        );
        view
    };
    assert!(!moves(returned("idle")), "nobody is at work yet");
    assert!(
        moves(returned("working")),
        "its agent at work lights the bar"
    );
}

#[test]
fn it_does_not_move_in_the_columns_without_a_bar() {
    for status in [
        Status::Backlog,
        Status::Ready,
        Status::Blocked,
        Status::Done,
        Status::Cancelled,
    ] {
        let mut view = with_agent(status, "working");
        view.checks.insert(1, checks(CheckState::Running, None));
        assert!(!moves(view), "{status}");
    }
}

#[test]
fn it_does_not_move_in_a_queue() {
    for status in [Status::Ready, Status::InProgress] {
        let mut view = with_agent(status, "working");
        view.queued_starts.insert(1, queued_start(1, &["S-2"], 1));
        assert!(!moves(view), "start queue, {status}");
    }

    for status in [Status::InProgress, Status::Review] {
        // Whether the agent waits for the checks itself or has ended its turn until then.
        for agent in ["working", AGENT_QUEUED] {
            let mut view = with_agent(status, agent);
            view.checks.insert(1, checks(CheckState::Pending, Some(2)));
            assert!(!moves(view), "check queue, {status}, {agent}");
            let mut view = elsewhere("air", status, agent);
            let dispatch = view.dispatches.get_mut(&1).expect("a dispatch");
            dispatch.check = Some(OpenCheck::Queued { ahead: 2 });
            assert!(!moves(view), "check queue there, {status}, {agent}");
        }
    }
    let mut view = with_agent(Status::Review, "idle");
    view.acceptances_ahead.insert(1, 3);
    assert!(!moves(view), "checks before the merge");

    // Also while a Finalizer prepares it ahead: the merge itself has to wait.
    for round in [
        queued_finalize(1, 2),
        queued_finalize(1, 0),
        prepared_ahead(1, AheadState::Preparing),
        prepared_ahead(1, AheadState::Ready),
    ] {
        let mut view = with_agent(Status::Review, "working");
        view.finalizes.insert(1, round);
        assert!(!moves(view), "merge queue");
    }
}

#[test]
fn it_does_not_move_while_the_card_waits_for_the_human() {
    let mut view = with_agent(Status::Review, "working");
    view.auto_reviews
        .insert(1, auto_review(1, AutoReviewStep::Stopped));
    assert!(!moves(view), "Automatic Review has stopped");

    let mut view = with_agent(Status::Review, "idle");
    let mut stopped = pending_finalize(1);
    stopped.stopped_at = Some("2026-12-31T11:59:00Z".to_string());
    view.finalizes.insert(1, stopped);
    assert!(!moves(view), "the Finalizer has stopped");

    // This takes the card to Blocked, though the review goes on.
    let mut view = with_agent(Status::Review, "working");
    let pending = finished_review(ReviewState::Pending);
    view.reviews.insert(1, pending);
    view.items[0].waiting = Some(waits(AgentRole::Reviewer));
    assert!(!moves(view), "the Reviewer is Waiting for Approval");

    // An approved item that the human has to accept.
    let mut view = with_agent(Status::Review, "idle");
    let approved = finished_review(ReviewState::Approved);
    view.reviews.insert(1, approved);
    view.your_turns.insert("S-1".to_string());
    assert!(!moves(view), "approved");
}

#[test]
fn it_does_not_move_when_the_agent_is_blocked_has_stopped_or_is_gone() {
    for status in [Status::InProgress, Status::Review] {
        for agent in ["blocked", "idle", "done", "gone", "unknown", "something"] {
            assert!(!moves(with_agent(status, agent)), "{status}, {agent}");
        }
        assert!(!moves(board(status)), "{status}, no agent");
    }

    let mut view = with_agent(Status::InProgress, "idle");
    view.completions.insert(1, Completion::Missing);
    assert!(!moves(view), "stopped without a report");
    // Until it goes on.
    let mut view = working();
    view.completions.insert(1, Completion::Missing);
    assert!(moves(view), "at work on its report");
}

#[test]
fn it_only_moves_for_another_machine_while_that_is_online() {
    let without_contact = |view: &mut BoardView| {
        let hub = view.hub.as_mut().expect("a hub");
        hub.listed_at = Some(at(0) - SignedDuration::from_mins(20));
    };
    for status in [Status::InProgress, Status::Review] {
        for agent in ["working", AGENT_CHECKING] {
            assert!(moves(elsewhere("air", status, agent)), "{status}, {agent}");
            // Offline, not connected yet, and not known to the Hub.
            for machine in ["studio", "vps", "cloud"] {
                let view = elsewhere(machine, status, agent);
                assert!(!moves(view), "{machine}, {status}, {agent}");
            }
            let mut view = elsewhere("air", status, agent);
            without_contact(&mut view);
            assert!(!moves(view), "no contact, {status}, {agent}");
            let mut view = elsewhere("air", status, agent);
            view.hub = None;
            assert!(!moves(view), "no hub, {status}, {agent}");
        }
        for (machine, expected) in [("air", true), ("studio", false)] {
            let mut view = elsewhere(machine, status, "idle");
            let dispatch = view.dispatches.get_mut(&1).expect("a dispatch");
            dispatch.check = Some(OpenCheck::Running);
            assert_eq!(moves(view), expected, "checks on {machine}, {status}");
        }
    }

    // Its agent is here, whether or not this computer reaches the Hub.
    let mut view = working();
    view.items[0].machine = Some("mini".to_string());
    view.hub = Some(HubLink::sample(view.now));
    without_contact(&mut view);
    view.hub.as_mut().expect("a hub").stopped = Some(HubStop::Revoked);
    assert!(moves(view));
}

/// The review and the merge are up to this computer, wherever the item was worked on.
#[test]
fn it_moves_for_a_review_here_although_the_other_machine_is_offline() {
    let mut view = elsewhere("studio", Status::Review, "idle");
    let pending = finished_review(ReviewState::Pending);
    view.reviews.insert(1, pending);
    assert!(moves(view));
    let mut view = elsewhere("studio", Status::Review, "idle");
    view.checks.insert(1, checks(CheckState::Running, None));
    assert!(moves(view));
}

#[test]
fn it_does_not_move_on_a_copy_that_is_not_updated() {
    let joined = |change: fn(&mut BoardView)| {
        let mut view = with_agent(Status::Review, "idle");
        show_joined(&mut view, "mac");
        // Its age would change in the header.
        view.joined.as_mut().expect("joined").made_at = None;
        let pending = finished_review(ReviewState::Pending);
        view.reviews.insert(1, pending);
        change(&mut view);
        view
    };
    assert!(moves(joined(|_| ())));
    // Without the Live Connection, the Background Timer still gets new ones.
    assert!(moves(joined(|view| {
        view.joined.as_mut().expect("joined").live.state = LiveState::Off;
    })));

    assert!(
        !moves(joined(|view| {
            view.joined.as_mut().expect("joined").live.state = LiveState::Disconnected;
        })),
        "disconnected"
    );
    assert!(
        !moves(joined(|view| {
            let joined = view.joined.as_mut().expect("joined");
            joined.live.state = LiveState::Off;
            joined.timer_runs = false;
        })),
        "nobody asks for new ones"
    );
    assert!(
        !moves(joined(|view| {
            let trouble = CopyTrouble::Other("disk full".to_string());
            view.joined.as_mut().expect("joined").trouble = Some(trouble);
        })),
        "it cannot be taken in"
    );
    assert!(
        !moves(joined(|view| {
            let seen = view.now - SignedDuration::from_mins(5);
            let hub = view.joined.as_mut().expect("joined").hub.as_mut();
            let mac = &mut hub.expect("a hub").machines[0];
            (mac.online, mac.last_seen_at) = (false, Some(seen));
        })),
        "the main machine is offline"
    );
}

/// The copy says how it is, and the card says the same as there.
#[test]
fn it_moves_on_a_copy_for_the_agents_of_the_main_machine() {
    let joined = |agent: &str| {
        let mut view = with_agent(Status::InProgress, agent);
        show_joined(&mut view, "mac");
        // Its age would change in the header.
        view.joined.as_mut().expect("joined").made_at = None;
        view.hub = view.joined.as_ref().expect("joined").hub.clone();
        view
    };
    for agent in ["working", AGENT_CHECKING] {
        assert!(moves(joined(agent)), "{agent}");
        // The human has chosen that Machine for it.
        let mut view = joined(agent);
        view.items[0].machine = Some("mac".to_string());
        assert!(moves(view), "{agent}, on mac");

        let mut view = joined(agent);
        view.joined.as_mut().expect("joined").live.state = LiveState::Disconnected;
        assert!(!moves(view), "{agent}, disconnected");
        let mut view = joined(agent);
        let seen = view.now - SignedDuration::from_mins(5);
        let hub = view.joined.as_mut().expect("joined").hub.as_mut();
        let mac = &mut hub.expect("a hub").machines[0];
        (mac.online, mac.last_seen_at) = (false, Some(seen));
        assert!(!moves(view), "{agent}, the main machine is offline");
    }
    for agent in [AGENT_QUEUED, "blocked", "idle", "done", "unknown"] {
        assert!(!moves(joined(agent)), "{agent}");
    }
    let mut exited = joined("working");
    exited.agent_status.clear();
    assert!(!moves(exited), "it has exited");
    // It waits for its checks itself, and these wait for their turn.
    let mut view = joined("working");
    view.checks.insert(1, checks(CheckState::Pending, Some(2)));
    assert!(!moves(view), "check queue");
}

#[test]
fn it_does_not_move_without_animations() {
    let mut view = working();
    assert!(moves_on(&mut view, SCREEN));
    // The very next frame goes by the new setting, in both directions.
    view.animations = false;
    let still = drawn(&view, SCREEN);
    assert_eq!(view.next_frame(at(0)), None);
    assert!(!moves_on(&mut view, SCREEN));
    let cells = bar(&still);
    let colors: BTreeSet<_> = cells.iter().map(|at| still[*at].fg.to_string()).collect();
    let expected = [priority_color(2), bar_rest(false)].map(|color| color.to_string());
    assert_eq!(colors, expected.into());
    view.animations = true;
    assert!(moves_on(&mut view, SCREEN));
}

/// The numbers are those of the demo that the user has chosen.
#[test]
fn the_light_comes_from_the_left_and_ends_with_the_step_that_is_being_done() {
    // Halfway over 17 cells it is at 8.5, and over 24 at 12.
    let near = |cell, phase, end, expected: f64| {
        let light = light_at(cell, phase, end);
        assert!((light - expected).abs() < 1e-9, "{cell}, {phase}: {light}");
    };
    near(8, 0.5, 17, 1.0 - 0.5 / 3.2);
    near(9, 0.5, 17, 1.0 - 0.5 / 3.2);
    near(11, 0.5, 17, 1.0 - 2.5 / 3.2);
    near(12, 0.5, 17, 0.0);
    near(12, 0.5, 24, 1.0);
    // At 17.25 it is behind the last cell, and nothing after that gets any of it.
    near(16, 0.85, 17, 1.0 - 1.25 / 3.2);
    near(17, 0.85, 17, 0.0);
    for end in [4, 17, 60] {
        for cell in 0..end {
            near(cell, 0.0, end, 0.0);
        }
    }

    let steps = Some(Steps { done: 4, total: 6 });
    // 13 of 20 cells are done, and a step has 4. Without steps, the bar has 24 cells.
    for (steps, cells, done, end) in [(steps, 20, 13, 17), (None, 24, 0, 24)] {
        let mut view = working();
        view.steps.clear();
        view.steps.extend(steps.map(|steps| (1, steps)));
        let places = bar(&drawn(&view, SCREEN));
        assert_eq!(places.len(), cells);
        let mut brightest = Vec::new();
        for frame in 0..20 {
            view.now = at(frame * 100);
            let screen = drawn(&view, SCREEN);
            let lights: Vec<f64> = (0..cells)
                .map(|cell| light_at(cell, frame as f64 / 20.0, end))
                .collect();
            for (cell, at) in places.iter().enumerate() {
                let color = bar_color(cell < done, false, 2, lights[cell]);
                assert_eq!(screen[*at].fg, color, "frame {frame}, cell {cell}");
            }
            let max = (0..cells).max_by(|a, b| lights[*a].total_cmp(&lights[*b]));
            brightest.extend(max.filter(|cell| lights[*cell] > 0.0));
        }
        assert!(brightest.is_sorted(), "{brightest:?}");
        assert_eq!((brightest[0], brightest.last()), (0, Some(&(end - 1))));
    }
}

/// In Review the bar shows the stages, and the light goes to the next of them.
#[test]
fn in_review_it_goes_as_far_as_the_stage_that_is_under_way() {
    let mut view = with_agent(Status::Review, "idle");
    let pending = finished_review(ReviewState::Pending);
    view.reviews.insert(1, pending);
    let stages = ReviewStages {
        checks: Some(StageState::Passed(None)),
        review: Some(StageState::UnderWay),
        is_accepted: false,
    };
    view.stages.insert(1, stages);
    let places = bar(&drawn(&view, SCREEN));
    assert_eq!(places.len(), 20);
    let mut lit = BTreeSet::new();
    let first = drawn(&view, SCREEN);
    for ms in (100..ROUND).step_by(100) {
        view.now = at(ms);
        lit.extend(changed(&first, &drawn(&view, SCREEN)));
    }
    // One of three stages is done, which is 7 of 20 cells.
    assert_eq!(lit, places[..14].iter().copied().collect());
}

#[test]
fn all_cards_are_lit_by_the_same_clock() {
    let mut view = working();
    let first = view.items[0].clone();
    for id in 2..=3 {
        let key = format!("S-{id}");
        view.items.push(Item {
            id,
            key,
            ..first.clone()
        });
        view.agent_status.insert(id, "working".to_string());
        view.steps.insert(id, Steps { done: 4, total: 6 });
    }
    for ms in [0, 700, 1300] {
        view.now = at(ms);
        let screen = drawn(&view, SCREEN);
        let colors: Vec<_> = bar(&screen).iter().map(|at| screen[*at].fg).collect();
        assert_eq!(colors.len(), 60);
        assert_eq!(colors[..20], colors[20..40], "{ms} ms");
        assert_eq!(colors[..20], colors[40..], "{ms} ms");
    }
}

#[test]
fn it_shows_on_a_selected_marked_expanded_landed_and_narrow_card_in_every_theme() {
    let check = |name: &str| {
        for selected in [false, true] {
            let mut view = working();
            view.marked.insert("S-1".to_string());
            view.selected_col = if selected { 2 } else { 0 };
            assert!(moves_on(&mut view, SCREEN), "{name}, {selected}");
            let screen = drawn(&view, SCREEN);
            let is_selected = screen[bar(&screen)[0]].bg == selection_bg();
            assert_eq!(is_selected, selected, "{name}");
            view.expand_column(2);
            assert!(moves_on(&mut view, SCREEN), "{name}, expanded, {selected}");
            assert!(bar(&drawn(&view, SCREEN)).len() > 80, "{name}");
        }

        let mut view = working();
        view.columns = vec![Status::InProgress];
        // Of a bar with four cells, and of none: there is only the number.
        assert!(moves_on(&mut view, Rect::new(0, 0, 14, 12)), "{name}");
        assert_eq!(bar(&drawn(&view, Rect::new(0, 0, 14, 12))).len(), 4);
        assert!(!moves_on(&mut view, Rect::new(0, 0, 13, 12)), "{name}");

        let mut view = working();
        view.items[0].status = Status::Ready;
        drawn(&view, SCREEN);
        let mut items = view.items.clone();
        items[0].status = Status::InProgress;
        view.refresh_items(items);
        drawn(&view, SCREEN);
        view.now = at(450);
        let landed = drawn(&view, SCREEN);
        assert!(view.has_landed(1));
        view.now = at(1000);
        let later = drawn(&view, SCREEN);
        assert!(view.has_landed(1));
        let changed = changed(&landed, &later);
        assert!(!changed.is_empty(), "{name}");
        let is_landed = |at: &(u16, u16)| later[*at].bg == landed_bg();
        assert!(changed.iter().all(is_landed), "{name}");
    };
    in_every_theme(check);
    without_shades(check);
}

/// What arrives at a terminal that is not known to show all colours. GNU Screen 4.0, for one, does
/// not understand a colour that is given as RGB, so that the light would look like the bar.
#[test]
fn without_shades_the_terminal_gets_colours_of_its_palette() {
    without_shades(|name| {
        for priority in 1..=5 {
            for is_selected in [false, true] {
                let what = format!("{name}, P{priority}, {is_selected}");
                let mut view = working();
                view.items[0].priority = priority;
                view.selected_col = if is_selected { 2 } else { 0 };
                let mut before = drawn(&view, SCREEN);
                let places = bar(&before);
                // The bar of a card that nobody works on looks the same.
                let cells = |screen: &Buffer| -> Vec<Cell> {
                    let places = bar(screen).into_iter();
                    places.map(|at| screen[at].clone()).collect()
                };
                view.agent_status.clear();
                assert_eq!(cells(&drawn(&view, SCREEN)), cells(&before), "{what}");
                view.agent_status.insert(1, "working".to_string());

                let mut seen = vec![BTreeSet::new(); places.len()];
                for ms in (100..=ROUND).step_by(100) {
                    view.now = at(ms);
                    let screen = drawn(&view, SCREEN);
                    let sent = colors_sent(before.diff(&screen));
                    let is_of_palette = |color: &String| color.starts_with("38;5;");
                    assert!(sent.iter().all(is_of_palette), "{what}, {ms} ms: {sent:?}");
                    for (seen, at) in seen.iter_mut().zip(&places) {
                        seen.extend(colors_sent(vec![(at.0, at.1, &screen[*at])]));
                    }
                    before = screen;
                }
                // Of 20 cells, the last three are for a step that nobody has begun. The others
                // still change where Screen has made 16 colours of them.
                for (cell, seen) in seen.iter().enumerate() {
                    let index = |color: &String| color.strip_prefix("38;5;")?.parse().ok();
                    let few = seen.iter().map(|it| index(it).expect("of the palette"));
                    let few: BTreeSet<u8> = few.map(in_16_colors).collect();
                    let is_lit = cell < 17;
                    assert_eq!(few.len() > 1, is_lit, "{what}, cell {cell}: {seen:?}");
                }
            }
        }
    });
}

#[test]
fn a_frame_is_due_ten_times_a_second() {
    let mut view = working();
    drawn(&view, SCREEN);
    let millis = |ms| Some(Duration::from_millis(ms));
    assert_eq!(view.next_frame(at(0)), millis(100));
    assert_eq!(view.next_frame(at(30)), millis(70));
    assert_eq!(view.next_frame(at(2050)), millis(50));
    for (ms, is_due) in [
        (50, false),
        (99, false),
        (100, true),
        (150, false),
        (1900, true),
        (2000, true),
        // A clock that is set back does no harm.
        (-3_600_000, true),
    ] {
        assert_eq!(view.advance_to(at(ms)), is_due, "{ms} ms");
    }
}

/// While a card glides, that sets the pace, and the light goes on in its frames.
#[test]
fn a_card_on_its_way_keeps_its_frames() {
    let mut view = working();
    let second = Item {
        id: 2,
        key: "S-2".to_string(),
        status: Status::Ready,
        ..view.items[0].clone()
    };
    view.items.push(second);
    view.now = at(-70);
    drawn(&view, SCREEN);

    let mut items = view.items.clone();
    items[1].status = Status::Review;
    view.refresh_items(items);
    view.now = at(30);
    let set_out = drawn(&view, SCREEN);
    let millis = |ms| Some(Duration::from_millis(ms));
    assert_eq!(view.next_frame(at(30)), millis(25));
    assert_eq!(view.next_frame(at(95)), millis(10));
    assert!(view.advance_to(at(95)));
    assert!(!view.advance_to(at(104)), "that is no frame of the card");
    assert!(view.advance_to(at(130)));
    let bar = bar(&set_out);
    let changed = changed(&set_out, &drawn(&view, SCREEN));
    assert!(changed.iter().any(|at| bar.contains(at)));

    // It rests, highlighted, and the light has its own frames again.
    view.now = at(480);
    drawn(&view, SCREEN);
    assert!(view.has_landed(2));
    assert_eq!(view.next_frame(at(480)), millis(20));
}

#[test]
fn a_card_that_is_out_of_sight_costs_no_frames() {
    let mut view = working();
    let first = view.items[0].clone();
    view.items.extend((2..=20).map(|id| Item {
        id,
        key: format!("S-{id}"),
        ..first.clone()
    }));
    view.columns = vec![Status::InProgress, Status::Review];
    let screen = Rect::new(0, 0, 60, 12);
    assert!(moves_on(&mut view, screen));
    // Scrolled out of its column.
    view.selected_row = 19;
    assert!(!moves_on(&mut view, screen));
    view.selected_row = 0;
    assert!(moves_on(&mut view, screen));
    // Its first lines are there, but not the bar.
    let low = Rect::new(0, 0, 60, 5);
    assert_eq!(bar(&drawn(&view, low)), []);
    assert!(!moves_on(&mut view, low));

    // In a column that is hidden by an expanded one, and hidden by the filter.
    let mut view = working();
    view.expand_column(5);
    assert!(!moves_on(&mut view, SCREEN));
    view.collapse_columns();
    assert!(moves_on(&mut view, SCREEN));
    view.filter = "nothing".to_string();
    assert!(!moves_on(&mut view, SCREEN));
}

/// It costs frames exactly as long as a part of the bar is beside the overlay.
#[test]
fn a_card_behind_an_overlay_costs_no_frames() {
    let mut seen = BTreeSet::new();
    for modal in MODALS {
        for screen in [SCREEN, Rect::new(0, 0, 80, 14)] {
            let mut view = opened(modal);
            let working = working();
            view.items = working.items;
            view.agent_status = working.agent_status;
            view.steps = working.steps;
            view.animations = true;
            view.now = working.now;
            // `moves_on` checks that the frames that the board wants differ.
            seen.insert((moves_on(&mut view, screen), modal == Modal::Planner));
        }
    }
    let expected = [(true, false), (false, false), (false, true)];
    assert_eq!(seen, expected.into());
}
