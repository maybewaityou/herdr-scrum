//! `board`: the process that shows the TUI, with its terminal, its main loop and the editors that
//! it starts.

use std::io::{IsTerminal, Stdout, Write};
use std::path::Path;
use std::time::Duration;

use anyhow::Context;
use crossterm::cursor::Show;
use crossterm::event::{
    DisableBracketedPaste, DisableMouseCapture, EnableBracketedPaste, EnableMouseCapture, Event,
    KeyEventKind,
};
use crossterm::terminal::{
    BeginSynchronizedUpdate, EndSynchronizedUpdate, EnterAlternateScreen, LeaveAlternateScreen,
    disable_raw_mode, enable_raw_mode,
};
use crossterm::{execute, queue};
use jiff::Timestamp;
use ratatui::Terminal;
use ratatui::backend::CrosstermBackend;
use ratatui::layout::Rect;

use crate::cli::BoardArgs;
use crate::commands::context::{Ctx, current_cwd, resolve_board_silently, resolve_board_unseen};
use crate::config::home_dir;
use crate::herdr::{Herdr, PluginContext, own_pane_id};
use crate::output;
use crate::process;
use crate::service::{
    BoardPane, RepoBoard, change_board_in_pane, edit_config_interactive, edit_item_interactive,
    edit_text_interactive, editor_command, give_up_board_in_pane, leave_board_pane,
    show_board_pane,
};
use crate::store::Store;
use crate::terminal;
use crate::tui::app::App;
use crate::tui::input::Input;
use crate::tui::ui::{self, status_text};

pub fn run(args: BoardArgs, ctx: Ctx<'_>) -> anyhow::Result<()> {
    if args.overlay {
        return show_overlay(ctx);
    }
    if !std::io::stdin().is_terminal() || !output::stdout().is_terminal() {
        anyhow::bail!("the board requires an interactive terminal");
    }

    let mut store = Store::open_default().context("open scrum database")?;
    let RepoBoard { board, moved_from } = resolve_board_silently(&mut store, ctx)?;
    // It may have been opened in an item's worktree. The board outlives that, and
    // programs do not run well in a directory that is gone.
    if let Some(repo) = &board.repo_root {
        let _ = std::env::set_current_dir(repo);
    }
    let config = ctx.config;
    crate::tui::ui::set_locale(config.ui.locale());
    let ui = &config.ui;
    let refresh = ui.refresh_interval();
    let mouse = ui.mouse_enabled();
    // There is nothing of its own in it to lose.
    if store.joined_board(board.id)?.is_none()
        && let Err(error) = crate::service::auto_backup(&store, &board, &config.backup)
    {
        eprintln!("backup: {error}");
    }
    let (enter, leave) = screen_sequences(mouse)?;
    // Before the board starts any thread.
    terminal::watch(enter, leave).context("failed to watch the terminal")?;
    let mut app = App::new(store, board, config.clone());
    app.view.columns = ui.columns();
    app.view.show_details = ui.details;
    app.view.mouse = mouse;
    if let Some(from) = moved_from {
        app.view.info(status_text!(
            "this board has followed its repository here from {}",
            from
        ));
    }

    process::have_helpers_end_with_us();
    enable_raw_mode().context("failed to enable raw mode")?;
    let mut stdout = screen();
    enter_screen(&mut stdout, mouse).context("failed to enter alternate screen")?;
    restore_terminal_on_panic();
    let mut input = Input::default();
    ui::set_theme(config.ui.theme(), || {
        input.ask_background(&mut stdout).ok().flatten()
    });

    let backend = CrosstermBackend::new(stdout);
    let mut terminal = Terminal::new(backend).context("failed to create terminal")?;
    let result = run_loop(&mut terminal, &mut app, &mut input, refresh, mouse);
    app.save_drafts();

    process::end_helpers();
    if let Some(pane) = own_pane_id() {
        leave_board_pane(&Herdr::new(), &pane);
    }
    let suspended = suspend_terminal(&mut terminal, &mut input);
    if terminal::is_gone() {
        // Whatever failed did so because of that, and nobody is there to read it. ratatui would
        // still try to say that it cannot show the cursor, and panic.
        std::mem::forget(terminal);
        return Ok(());
    }
    suspended.and(result)
}

/// How long the board waits for a key at most before it looks for news.
const IDLE: Duration = Duration::from_millis(250);

/// What the board draws on. Unlike a command, it has nothing left to do without that.
#[expect(
    clippy::disallowed_methods,
    reason = "the board stops if it cannot draw"
)]
fn screen() -> Stdout {
    std::io::stdout()
}

/// Switch on all that the board needs from the terminal. [`leave_screen`] switches
/// it off again: what stays on disturbs whatever runs in the terminal next.
fn enter_screen(terminal: &mut impl Write, mouse: bool) -> std::io::Result<()> {
    execute!(terminal, EnterAlternateScreen, EnableBracketedPaste)?;
    if mouse {
        execute!(terminal, EnableMouseCapture)?;
    }
    Ok(())
}

fn leave_screen(terminal: &mut impl Write) -> std::io::Result<()> {
    execute!(
        terminal,
        // The board may be in the middle of a frame.
        EndSynchronizedUpdate,
        DisableMouseCapture,
        DisableBracketedPaste,
        LeaveAlternateScreen
    )
}

/// The sequences that enter the screen and leave it, also to be written while the board is
/// stopping for a SIGTSTP.
fn screen_sequences(mouse: bool) -> anyhow::Result<(Vec<u8>, Vec<u8>)> {
    let mut enter = Vec::new();
    enter_screen(&mut enter, mouse).context("failed to enter alternate screen")?;
    let mut leave = Vec::new();
    leave_screen(&mut leave).context("failed to leave alternate screen")?;
    execute!(&mut leave, Show).context("failed to show cursor")?;
    Ok((enter, leave))
}

fn restore_terminal_on_panic() {
    let original_hook = std::panic::take_hook();
    std::panic::set_hook(Box::new(move |info| {
        let _ = disable_raw_mode();
        let _ = leave_screen(&mut screen());
        original_hook(info);
    }));
}

fn show_overlay(ctx: Ctx<'_>) -> anyhow::Result<()> {
    let mut store = Store::open_default().context("open scrum database")?;
    let board = resolve_board_unseen(&mut store, ctx)?;
    let pressed_in = PluginContext::from_env()
        .and_then(|context| context.focused_pane_id)
        .or_else(own_pane_id);
    let shown = show_board_pane(&Herdr::new(), &board, &current_cwd(), pressed_in.as_deref())?;
    match shown {
        BoardPane::Opened(pane) => println!("opened {} in {pane}", board.name),
        BoardPane::Focused(pane) => println!("{} is already open in {pane}", board.name),
        BoardPane::Moved(pane) => println!("moved {} here, to {pane}", board.name),
        BoardPane::Visited { pane, why } => {
            println!(
                "{} stays in {pane}, because it cannot move: {why}",
                board.name
            );
        }
    }
    Ok(())
}

fn run_loop(
    terminal: &mut Terminal<CrosstermBackend<Stdout>>,
    app: &mut App,
    input: &mut Input,
    refresh: Duration,
    mouse: bool,
) -> anyhow::Result<()> {
    let mut changed = true;
    // Where the mouse is means something only on what was drawn last.
    let mut screen = Rect::default();
    while !terminal::is_gone() {
        if terminal::take_resumed() {
            // The terminal may have changed size while the board was in the background.
            input.resumed();
            terminal.resize(terminal.size()?.into())?;
            app.view.forget_motion();
            changed = true;
        }
        // First, because the results are about boards as well.
        changed |= app.notice_deleted_boards();
        // Fold in any background start results before drawing: the form was
        // closed when the start began, so the user sees progress instead of a
        // modal frozen behind a blocking `herdr agent start`.
        changed |= app.poll_start_results();
        changed |= app.poll_planner_results();
        changed |= app.poll_left_boards();
        changed |= app.poll_changes();
        changed |= app.poll_push();
        changed |= app.reload_if_changed();
        changed |= app.view.advance_to(Timestamp::now());
        app.keep_text_box();
        if app.take_loss() {
            give_up_pane(app);
        }

        // To draw a long board takes time, which an idle one must not take.
        if changed {
            app.prepare_frame();
            screen = draw(terminal, app)?;
        }

        if app.refresh_due(refresh) {
            app.reload();
            changed = true;
            // A click belongs to the cards on the screen, so they come first.
            continue;
        }

        // Only what moves on the screen needs more frames than that.
        let next_frame = app.view.next_frame(Timestamp::now());
        let wait = next_frame.map_or(IDLE, |next| next.min(IDLE));
        let Some((event, came)) = input.next(wait)? else {
            changed = false;
            continue;
        };
        changed = match event {
            // The terminal reports every move of the pointer.
            Event::Mouse(event) => app.handle_mouse(event, came, screen),
            Event::Key(key) if key.kind != KeyEventKind::Press => false,
            Event::Key(key) => {
                app.handle_key(key.code, key.modifiers);
                true
            }
            Event::Paste(text) => {
                app.handle_paste(&text);
                true
            }
            _ => true,
        };
        if app.should_quit {
            break;
        }
        // A double click can ask for the same as a key.
        do_what_was_asked_for(terminal, app, input, mouse)?;
    }

    Ok(())
}

/// Draw a frame, and return the area of the screen. If anything can move, the terminal is asked to
/// show each frame as a whole; one that cannot do that ignores it.
fn draw(terminal: &mut Terminal<CrosstermBackend<Stdout>>, app: &App) -> std::io::Result<Rect> {
    let as_a_whole = app.view.animations;
    if as_a_whole {
        queue!(terminal.backend_mut(), BeginSynchronizedUpdate)?;
    }
    let drawn = terminal.draw(|frame| ui::draw(frame, &app.view));
    let area = drawn.map(|frame| frame.area);
    if as_a_whole {
        execute!(terminal.backend_mut(), EndSynchronizedUpdate)?;
    }
    area
}

/// What a key or a click has asked for and the board cannot do by itself.
fn do_what_was_asked_for(
    terminal: &mut Terminal<CrosstermBackend<Stdout>>,
    app: &mut App,
    input: &mut Input,
    mouse: bool,
) -> anyhow::Result<()> {
    if app.take_arrival() {
        follow_board(app);
    }
    if let Some(item_key) = app.take_edit_request() {
        if app.is_joined() {
            let wish = with_the_terminal(terminal, app, input, mouse, |app| {
                app.edit_elsewhere(&item_key, &editor_command())
            })?;
            app.edited_elsewhere(&item_key, wish);
        } else {
            let result = with_the_terminal(terminal, app, input, mouse, |app| {
                edit_item_interactive(&mut app.store, &app.board, &app.config, &item_key, None)
            })?;
            match result {
                Ok(edited) => app.edited(&edited),
                Err(error) => app.edit_failed(&error),
            }
        }
        app.reload_requested = true;
    }

    // An editor can have the terminal for a long time.
    app.keep_text_box();
    if let Some(request) = app.take_long_text_request() {
        let result = with_the_terminal(terminal, app, input, mouse, |_| {
            edit_text_interactive(&request.initial)
        })?;
        match result {
            Ok(edited) => app.apply_long_text(request.target, edited),
            Err(error) => app
                .view
                .error(status_text!("text edit: {}", format_args!("{error:#}"))),
        }
    }
    if let Some(path) = app.take_config_request() {
        let edited = with_the_terminal(terminal, app, input, mouse, |_| {
            edit_config_interactive(&path)
        })?;
        app.config_edited(edited);
    }
    if app.reload_requested {
        app.reload_requested = false;
        app.reload();
    }
    Ok(())
}

/// Let an editor have the terminal while `edit` runs.
fn with_the_terminal<T>(
    terminal: &mut Terminal<CrosstermBackend<Stdout>>,
    app: &mut App,
    input: &mut Input,
    mouse: bool,
    edit: impl FnOnce(&mut App) -> T,
) -> anyhow::Result<T> {
    suspend_terminal(terminal, input)?;
    let result = edit(app);
    resume_terminal(terminal, mouse)?;
    app.view.forget_motion();
    Ok(result)
}

/// Have the shortcut in the repository of the deleted board open another window for the
/// next board there, instead of bringing this one, which only says that it is deleted.
fn give_up_pane(app: &mut App) {
    if let Some(pane) = own_pane_id()
        && let Err(error) = give_up_board_in_pane(&Herdr::new(), &pane)
    {
        let error = format!("{error:#}");
        app.view
            .error(status_text!("the shortcut may still lead here: {}", error));
    }
}

/// Have the process and its pane belong to the board that has come on the screen in place
/// of another one.
fn follow_board(app: &mut App) {
    // What runs without a directory of its own must not run in the repository before.
    let repo = app.board.repo_root.as_deref().map(Path::new);
    if !repo.is_some_and(|repo| std::env::set_current_dir(repo).is_ok()) {
        let _ = std::env::set_current_dir(home_dir());
    }
    if let Some(pane) = own_pane_id()
        && let Err(error) = change_board_in_pane(&Herdr::new(), &pane, app.own_board())
    {
        let error = format!("{error:#}");
        let text = status_text!("the shortcut may not find this board: {}", error);
        app.report_later(text, true);
    }
    if !app.is_joined()
        && let Err(error) = crate::service::auto_backup(&app.store, &app.board, &app.config.backup)
    {
        app.report_later(status_text!("backup: {}", error), true);
    }
}

fn suspend_terminal(
    terminal: &mut Terminal<CrosstermBackend<Stdout>>,
    input: &mut Input,
) -> anyhow::Result<()> {
    input.hand_over();
    disable_raw_mode().context("failed to disable raw mode")?;
    leave_screen(terminal.backend_mut()).context("failed to leave alternate screen")?;
    terminal.show_cursor().context("failed to show cursor")?;
    Ok(())
}

fn resume_terminal(
    terminal: &mut Terminal<CrosstermBackend<Stdout>>,
    mouse: bool,
) -> anyhow::Result<()> {
    enable_raw_mode().context("failed to enable raw mode")?;
    enter_screen(terminal.backend_mut(), mouse).context("failed to enter alternate screen")?;
    terminal.clear().context("failed to clear terminal")?;
    Ok(())
}

#[cfg(test)]
mod tests {
    use std::process::Command;

    use super::*;
    use crate::process;

    /// The private modes that `output` leaves switched on.
    fn modes_left_on(output: &str) -> Vec<&str> {
        let mut on = Vec::new();
        for sequence in output.split("\x1b[?").skip(1) {
            let end = sequence.find(['h', 'l']).expect("a mode is set or reset");
            let mode = &sequence[..end];
            on.retain(|it| *it != mode);
            if sequence[end..].starts_with('h') {
                on.push(mode);
            }
        }
        on
    }

    #[test]
    fn leaving_the_screen_switches_off_all_that_entering_switched_on() {
        for mouse in [false, true] {
            let mut output = Vec::new();
            enter_screen(&mut output, mouse).expect("enter");
            let entered = String::from_utf8(output.clone()).expect("utf-8");
            let on = modes_left_on(&entered);
            assert!(on.contains(&"2004"), "bracketed paste: {on:?}");
            assert_eq!(on.contains(&"1000"), mouse, "mouse: {on:?}");

            leave_screen(&mut output).expect("leave");
            let left = String::from_utf8(output).expect("utf-8");
            assert!(modes_left_on(&left).is_empty(), "{left:?}");
        }
    }

    /// Crashes the process that the test below starts, and does nothing otherwise.
    #[test]
    fn crash_with_the_screen_on() {
        if std::env::var_os("HERDR_SCRUM_TEST_CRASH").is_some() {
            enter_screen(&mut screen(), true).expect("enter");
            restore_terminal_on_panic();
            panic!("the board crashed");
        }
    }

    #[test]
    fn a_crash_leaves_the_screen_before_it_says_why() {
        let output = process::output(
            Command::new(std::env::current_exe().expect("this test binary"))
                .args(["--exact", "--nocapture"])
                .arg("commands::board::tests::crash_with_the_screen_on")
                .env("HERDR_SCRUM_TEST_CRASH", "1"),
        )
        .expect("run it");
        let screen = String::from_utf8_lossy(&output.stdout);
        let message = String::from_utf8_lossy(&output.stderr);
        assert!(!output.status.success(), "{screen}");
        assert!(message.contains("the board crashed"), "{message}");
        assert!(screen.contains("\x1b[?2004h"), "{screen:?}");
        assert!(modes_left_on(&screen).is_empty(), "{screen:?}");
    }
}
