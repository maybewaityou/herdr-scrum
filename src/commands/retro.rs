use std::io::{BufRead, IsTerminal, Write};
use std::path::{Path, PathBuf};
use std::process::Command;

use anyhow::{Context, anyhow, bail};

use crate::cli::{RetroActionsArgs, RetroAddActionArgs, RetroArgs, RetroCommand, RetroWriteArgs};
use crate::commands::context::{Ctx, look_up_board, resolve_board};
use crate::commands::item::read_text_file;
use crate::config::Config;
use crate::domain::{Board, Sprint};
use crate::service::retro::{
    NewAction, RetroNotes, action_origin, add_action, build_retro, draft_system_prompt,
    improvement_items, is_open, request_draft, retro_doc_path, write_retro,
};
use crate::service::sprint_events::{DocumentOutcome, event_sprint};
use crate::service::{edit_text_interactive, planner_cwd};
use crate::store::Store;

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
        println!("{}", serde_json::to_string_pretty(&item)?);
    } else {
        println!(
            "{} added to the Product Backlog as an improvement (from {})",
            item.key, sprint.name
        );
    }
    Ok(())
}

fn actions(args: RetroActionsArgs, ctx: Ctx<'_>) -> anyhow::Result<()> {
    let mut store = Store::open_default().context("open scrum database")?;
    let board = look_up_board(&mut store, ctx)?.board;
    let mut items = improvement_items(&store, board.id)?;
    if !args.all {
        items.retain(is_open);
    }
    if args.json {
        println!("{}", serde_json::to_string_pretty(&items)?);
        return Ok(());
    }
    if items.is_empty() {
        println!("no retrospective action items");
        return Ok(());
    }
    for item in &items {
        println!(
            "{:<6} {:<12} {:<20} {}",
            item.key,
            item.status.label(),
            action_origin(item).unwrap_or("-"),
            item.title
        );
    }
    Ok(())
}

fn write(args: RetroWriteArgs, ctx: Ctx<'_>) -> anyhow::Result<()> {
    let mut store = Store::open_default().context("open scrum database")?;
    let board = look_up_board(&mut store, ctx)?.board;
    let sprint = event_sprint(&store, board.id, args.sprint.as_deref())?;
    let interactive =
        !args.json && std::io::stdin().is_terminal() && std::io::stdout().is_terminal();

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
    let notes = match args.from.as_deref() {
        Some(file) => RetroNotes::parse(&read_text_file(file)?),
        None if args.draft => {
            // Find out now, not after the planner and the human did their part.
            if path.exists() && !args.force {
                return Err(exists());
            }
            let draft = draft_notes(&store, ctx.config, &board, &sprint)?;
            match edit_notes(draft, &path)? {
                Some(notes) => notes,
                None => return Ok(()),
            }
        }
        None => RetroNotes::default(),
    };

    let written = write_retro(&mut store, &board, &sprint, &notes, &path, args.force)?;
    if written.outcome == DocumentOutcome::Kept {
        return Err(exists());
    }

    if args.edit {
        if !std::io::stdin().is_terminal() || !std::io::stdout().is_terminal() {
            bail!("--edit requires an interactive terminal; the file was written already");
        }
        open_editor(&path)?;
    }

    if args.json {
        println!(
            "{}",
            serde_json::to_string_pretty(&serde_json::json!({
                "path": path.display().to_string(),
                "sprint": sprint,
                "written": true,
                "actions": written.created,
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

/// Let the human edit the notes until they are ready to be written to `path`.
/// `None` when the human decides against it; the notes are printed then.
fn edit_notes(mut notes: RetroNotes, path: &Path) -> anyhow::Result<Option<RetroNotes>> {
    loop {
        notes = RetroNotes::parse(&edit_text_interactive(&notes.to_markdown(EDIT_HINT))?);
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
        std::io::stdout().flush()?;
        let mut answer = String::new();
        std::io::stdin().lock().read_line(&mut answer)?;
        match answer.trim().to_ascii_lowercase().as_str() {
            "y" | "yes" => return Ok(Some(notes)),
            "e" | "edit" => {}
            _ => {
                print!("{}", notes.to_markdown(EDIT_HINT));
                println!("\nnot written; save the notes above to use them with `--from FILE`");
                return Ok(None);
            }
        }
    }
}

fn open_editor(path: &Path) -> anyhow::Result<()> {
    let editor = std::env::var("VISUAL")
        .or_else(|_| std::env::var("EDITOR"))
        .unwrap_or_else(|_| "vi".to_string());
    let status = Command::new("sh")
        .arg("-c")
        .arg(format!("{editor} \"$1\""))
        .arg("sh")
        .arg(path)
        .status()
        .with_context(|| format!("run editor: {editor}"))?;
    if !status.success() {
        bail!("editor exited with {status}");
    }
    Ok(())
}
