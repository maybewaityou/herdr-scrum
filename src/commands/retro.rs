//! `retro`: writing the Retrospective of a sprint, also from a Retro Draft, and its Action Items.

use std::io::{BufRead, IsTerminal, Write};
use std::path::{Path, PathBuf};

use anyhow::{Context, anyhow, bail};

use crate::cli::{RetroActionsArgs, RetroAddActionArgs, RetroArgs, RetroCommand, RetroWriteArgs};
use crate::commands::context::{Ctx, look_up_board, look_up_own_board, resolve_board};
use crate::commands::item::read_text_file;
use crate::config::{Config, unsaved_dir};
use crate::domain::{Board, ShownItem, Sprint};
use crate::output;
use crate::service::retro::{
    NewAction, RetroNotes, action_origin, add_action, build_retro, draft_system_prompt,
    improvement_items, is_open, request_draft, retro_doc_path, write_retro,
};
use crate::service::sprint_events::{DocumentOutcome, event_sprint};
use crate::service::{Unsaved, UnsavedText, editor_command, planner_cwd, retro_text, run_editor};
use crate::store::Store;
use crate::tui::ui::padded;

/// On top of the notes that `--draft` hands to the human.
const EDIT_HINT: &str =
    "Edit the notes. Mark an action with [x] to put it into the Product Backlog.";

pub fn run(args: RetroArgs, ctx: Ctx<'_>) -> anyhow::Result<()> {
    match args.command {
        RetroCommand::Write(args) => write(args, ctx),
        RetroCommand::AddAction(args) => add(args, ctx),
        RetroCommand::Actions(args) => actions(args, ctx),
    }
}

fn add(args: RetroAddActionArgs, ctx: Ctx<'_>) -> anyhow::Result<()> {
    let mut store = Store::open_default().context("open scrum database")?;
    let board = resolve_board(&mut store, ctx)?.board;
    let sprint = event_sprint(&store, board.id, args.sprint.as_deref())?;
    let action = NewAction {
        text: args.text,
        acceptance: args.accept,
        priority: args.priority,
        points: args.points,
    };
    let item = add_action(&mut store, &board, &sprint, action)?;
    if args.json {
        println!("{}", serde_json::to_string_pretty(&ShownItem(&item))?);
    } else {
        println!(
            "{} added to the Product Backlog as an improvement (from {})",
            item.key, sprint.name
        );
    }
    Ok(())
}

fn actions(args: RetroActionsArgs, ctx: Ctx<'_>) -> anyhow::Result<()> {
    let (store, board) = look_up_board(ctx)?;
    let mut items = improvement_items(&store, board.id)?;
    if !args.all {
        items.retain(is_open);
    }
    if args.json {
        println!(
            "{}",
            serde_json::to_string_pretty(&items.iter().map(ShownItem).collect::<Vec<_>>())?
        );
        return Ok(());
    }
    if items.is_empty() {
        println!("no retrospective action items");
        return Ok(());
    }
    for item in &items {
        println!(
            "{:<6} {:<12} {} {}",
            item.key,
            item.column().label(),
            padded(action_origin(item).unwrap_or("-"), 20),
            item.title
        );
    }
    Ok(())
}

fn write(args: RetroWriteArgs, ctx: Ctx<'_>) -> anyhow::Result<()> {
    let (mut store, board) = look_up_own_board(ctx)?;
    let sprint = event_sprint(&store, board.id, args.sprint.as_deref())?;
    let interactive =
        !args.json && std::io::stdin().is_terminal() && output::stdout().is_terminal();

    if args.draft && !interactive {
        return print_draft(&store, ctx.config, &board, &sprint, args.json);
    }
    let path = match args.out.as_deref() {
        Some(path) => PathBuf::from(path),
        None => retro_doc_path(&board, &sprint)
            .ok_or_else(|| anyhow!("board {} has no repository root; pass --out", board.slug))?,
    };
    let exists = || {
        anyhow!(
            "{} already exists; pass --force to overwrite",
            path.display()
        )
    };
    let mut edited = None;
    let notes = match args.from.as_deref() {
        Some(file) => RetroNotes::parse(&read_text_file(file)?),
        None if args.draft => {
            // Find out now, not after the planner and the human did their part.
            if path.exists() && !args.force {
                return Err(exists());
            }
            let (name, what) = retro_text(&sprint);
            let mut edit = UnsavedText::open(&unsaved_dir(), &board, &name, &what, "")?;
            let notes = edit_notes(&mut edit, &path, || {
                draft_notes(&store, ctx.config, &board, &sprint)
            });
            match notes {
                Ok(Some(notes)) => {
                    edited = Some(edit);
                    notes
                }
                Ok(None) => {
                    let kept = edit.keep("", anyhow!("you chose not to write it yet"));
                    match kept.downcast_ref::<Unsaved>() {
                        Some(unsaved) => println!("{}", going_on(unsaved)),
                        None => println!("not written"),
                    }
                    return Ok(());
                }
                Err(error) => return Err(keep_notes(edit, error)),
            }
        }
        None => RetroNotes::default(),
    };

    let written =
        write_retro(&mut store, &board, &sprint, &notes, &path, args.force).and_then(|written| {
            match written.outcome {
                DocumentOutcome::Written => Ok(written),
                DocumentOutcome::Kept => Err(exists()),
            }
        });
    let written = match (written, edited) {
        (Ok(written), edited) => {
            if let Some(edit) = edited {
                edit.saved();
            }
            written
        }
        (Err(error), Some(edit)) => return Err(keep_notes(edit, error)),
        (Err(error), None) => return Err(error),
    };

    if args.edit {
        if !std::io::stdin().is_terminal() || !output::stdout().is_terminal() {
            bail!("--edit requires an interactive terminal; the file was written already");
        }
        run_editor(&editor_command(), &path)
            .with_context(|| format!("{} was written, but not edited", path.display()))?;
    }

    if args.json {
        println!(
            "{}",
            serde_json::to_string_pretty(&serde_json::json!({
                "path": path.display().to_string(),
                "sprint": sprint,
                "written": true,
                "actions": written.created.iter().map(ShownItem).collect::<Vec<_>>(),
            }))?
        );
    } else {
        println!("wrote {}", path.display());
        for item in &written.created {
            println!("{} added to the Product Backlog: {}", item.key, item.title);
        }
    }
    Ok(())
}

/// Ask the planner to draft the notes.
fn draft_notes(
    store: &Store,
    config: &Config,
    board: &Board,
    sprint: &Sprint,
) -> anyhow::Result<RetroNotes> {
    let retro = build_retro(store, board, sprint)?;
    let mut notes = RetroNotes::default();
    let system = draft_system_prompt(board, &retro, &notes, &config.agent_language());
    eprintln!(
        "asking the planner to draft the retrospective of {}…",
        sprint.name
    );
    let draft = request_draft(&config.sprint_planner, &system, &planner_cwd(board))?;
    notes.add_draft(&draft);
    Ok(notes)
}

/// Nobody is there to edit the draft, so nothing is written.
fn print_draft(
    store: &Store,
    config: &Config,
    board: &Board,
    sprint: &Sprint,
    json: bool,
) -> anyhow::Result<()> {
    let notes = draft_notes(store, config, board, sprint)?;
    let markdown = notes.to_markdown(EDIT_HINT);
    if json {
        println!(
            "{}",
            serde_json::to_string_pretty(&serde_json::json!({
                "sprint": sprint,
                "written": false,
                "draft": notes,
                "markdown": markdown,
            }))?
        );
    } else {
        print!("{markdown}");
        eprintln!("not written; edit the draft, then pass it to `retro write --from FILE`");
    }
    Ok(())
}

/// Keep the notes that could not be written, and say how to go on.
fn keep_notes(edit: UnsavedText, error: anyhow::Error) -> anyhow::Error {
    let error = edit.keep("", error);
    match error.downcast_ref::<Unsaved>() {
        Some(unsaved) => anyhow!(going_on(unsaved)),
        None => error,
    }
}

fn going_on(unsaved: &Unsaved) -> String {
    format!(
        "{unsaved}\n`retro write --draft` goes on from there, \
         `retro write --from FILE` writes it as it is"
    )
}

/// Let the human edit the notes until they are ready to be written to `path`. They start
/// from what an earlier edit left, or else from a draft. `None` when the human decides
/// against it.
fn edit_notes(
    edit: &mut UnsavedText,
    path: &Path,
    draft: impl FnOnce() -> anyhow::Result<RetroNotes>,
) -> anyhow::Result<Option<RetroNotes>> {
    let mut text = match edit.kept() {
        Some(text) => {
            eprintln!("going on from the notes in {}", edit.path().display());
            text.to_string()
        }
        None => draft()?.to_markdown(EDIT_HINT),
    };
    loop {
        let notes = RetroNotes::parse(&edit.edit(&editor_command(), &text, None)?);
        let selected: Vec<&str> = notes
            .actions
            .iter()
            .filter(|action| action.selected)
            .map(|action| action.text.as_str())
            .collect();
        println!("for the Product Backlog: {} action(s)", selected.len());
        for text in selected {
            println!("  {text}");
        }
        print!("write {}? [y]es / [e]dit again / [N]o ", path.display());
        output::stdout().flush()?;
        let mut answer = String::new();
        std::io::stdin().lock().read_line(&mut answer)?;
        match answer.trim().to_ascii_lowercase().as_str() {
            "y" | "yes" => return Ok(Some(notes)),
            "e" | "edit" => text = notes.to_markdown(EDIT_HINT),
            _ => return Ok(None),
        }
    }
}
