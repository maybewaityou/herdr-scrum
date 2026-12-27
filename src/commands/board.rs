use std::io::{IsTerminal, Stdout};
use std::time::Duration;

use anyhow::Context;
use crossterm::event::{self, DisableMouseCapture, EnableMouseCapture, Event, KeyEventKind};
use crossterm::execute;
use crossterm::terminal::{
    EnterAlternateScreen, LeaveAlternateScreen, disable_raw_mode, enable_raw_mode,
};
use ratatui::Terminal;
use ratatui::backend::CrosstermBackend;

use crate::cli::BoardArgs;
use crate::commands::context::{Ctx, current_cwd, resolve_board};
use crate::herdr::{Herdr, PluginContext, own_pane_id};
use crate::service::{
    BoardPane, edit_item_interactive, edit_text_interactive, leave_board_pane, show_board_pane,
};
use crate::store::Store;
use crate::tui::app::App;
use crate::tui::ui;

pub fn run(args: BoardArgs, ctx: Ctx<'_>) -> anyhow::Result<()> {
    if args.overlay {
        return show_overlay(ctx);
    }
    if !std::io::stdin().is_terminal() || !std::io::stdout().is_terminal() {
        anyhow::bail!("the board requires an interactive terminal");
    }

    let mut store = Store::open_default().context("open scrum database")?;
    let board = resolve_board(&mut store, ctx)?.board;
    // It may have been opened in an item's worktree. The board outlives that, and
    // programs do not run well in a directory that is gone.
    if let Some(repo) = &board.repo_root {
        let _ = std::env::set_current_dir(repo);
    }
    let config = ctx.config;
    crate::tui::ui::set_theme(config.ui.theme());
    crate::tui::ui::set_locale(config.ui.locale());
    let ui = &config.ui;
    let refresh = ui.refresh_interval();
    let mouse = ui.mouse_enabled();
    if let Err(error) = crate::service::auto_backup(&store, &board, &config.backup) {
        eprintln!("backup: {error}");
    }
    let mut app = App::new(store, board, config.clone());
    app.view.columns = ui.columns();
    app.view.show_details = ui.details;

    enable_raw_mode().context("failed to enable raw mode")?;
    let mut stdout = std::io::stdout();
    execute!(stdout, EnterAlternateScreen).context("failed to enter alternate screen")?;
    if mouse {
        execute!(stdout, EnableMouseCapture).context("failed to enable mouse capture")?;
    }

    let original_hook = std::panic::take_hook();
    std::panic::set_hook(Box::new(move |info| {
        let _ = disable_raw_mode();
        let _ = execute!(std::io::stdout(), LeaveAlternateScreen, DisableMouseCapture);
        original_hook(info);
    }));

    let backend = CrosstermBackend::new(stdout);
    let mut terminal = Terminal::new(backend).context("failed to create terminal")?;
    let result = run_loop(&mut terminal, &mut app, refresh, mouse);

    if let Some(pane) = own_pane_id() {
        leave_board_pane(&Herdr::new(), &pane);
    }
    disable_raw_mode().context("failed to disable raw mode")?;
    execute!(
        terminal.backend_mut(),
        LeaveAlternateScreen,
        DisableMouseCapture
    )
    .context("failed to leave alternate screen")?;
    terminal.show_cursor().context("failed to show cursor")?;

    result
}

fn show_overlay(ctx: Ctx<'_>) -> anyhow::Result<()> {
    let mut store = Store::open_default().context("open scrum database")?;
    let board = resolve_board(&mut store, ctx)?.board;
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
    refresh: Duration,
    mouse: bool,
) -> anyhow::Result<()> {
    loop {
        // Fold in any background start results before drawing: the form was
        // closed when the start began, so the user sees progress instead of a
        // modal frozen behind a blocking `herdr agent start`.
        app.poll_start_results();
        app.poll_planner_results();
        app.reload_if_changed();

        // Best effort: the details panel shows no events rather than failing.
        let _ = app.ensure_selected_events();
        terminal.draw(|frame| ui::draw(frame, &app.view))?;

        if app.refresh_due(refresh) {
            app.reload();
        }

        if event::poll(Duration::from_millis(250))? {
            let event = event::read()?;
            if let Event::Mouse(mouse) = event {
                app.handle_mouse(mouse);
                continue;
            }
            if let Event::Key(key) = event {
                if key.kind != KeyEventKind::Press {
                    continue;
                }
                app.handle_key(key.code, key.modifiers);
                if app.should_quit {
                    break;
                }
                if let Some(item_key) = app.take_edit_request() {
                    suspend_terminal(terminal, mouse)?;
                    let result = edit_item_interactive(&mut app.store, &app.board, &item_key);
                    resume_terminal(terminal, mouse)?;
                    match result {
                        Ok(item) => app.view.info(format!("{} updated", item.key)),
                        Err(error) => app.view.error(format!("edit: {error}")),
                    }
                    app.reload_requested = true;
                }

                if let Some(request) = app.take_long_text_request() {
                    suspend_terminal(terminal, mouse)?;
                    let result = edit_text_interactive(&request.initial);
                    resume_terminal(terminal, mouse)?;
                    match result {
                        Ok(text) => {
                            app.apply_long_text(request.target, text);
                            app.view.info("long text updated".to_string());
                        }
                        Err(error) => app.view.error(format!("text edit: {error}")),
                    }
                }
                if app.reload_requested {
                    app.reload_requested = false;
                    app.reload();
                }
            }
        }
    }

    Ok(())
}

fn suspend_terminal(
    terminal: &mut Terminal<CrosstermBackend<Stdout>>,
    mouse: bool,
) -> anyhow::Result<()> {
    disable_raw_mode().context("failed to disable raw mode")?;
    if mouse {
        execute!(terminal.backend_mut(), DisableMouseCapture)
            .context("failed to disable mouse capture")?;
    }
    execute!(terminal.backend_mut(), LeaveAlternateScreen)
        .context("failed to leave alternate screen")?;
    terminal.show_cursor().context("failed to show cursor")?;
    Ok(())
}

fn resume_terminal(
    terminal: &mut Terminal<CrosstermBackend<Stdout>>,
    mouse: bool,
) -> anyhow::Result<()> {
    enable_raw_mode().context("failed to enable raw mode")?;
    execute!(terminal.backend_mut(), EnterAlternateScreen)
        .context("failed to enter alternate screen")?;
    if mouse {
        execute!(terminal.backend_mut(), EnableMouseCapture)
            .context("failed to enable mouse capture")?;
    }
    terminal.clear().context("failed to clear terminal")?;
    Ok(())
}
