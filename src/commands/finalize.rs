use anyhow::{Context, anyhow};

use crate::cli::{
    FinalizeCancelArgs, FinalizeCommand, FinalizeFailArgs, FinalizeFinishArgs, FinalizeShowArgs,
    FinalizeStartArgs,
};
use crate::commands::context::resolve_board;
use crate::config::Config;
use crate::domain::ItemFinalize;
use crate::herdr::Herdr;
use crate::service::{
    FinalizeOptions, finish_finalize, refresh_item_badges, refresh_workspace_summary,
    request_finalize,
};
use crate::store::Store;

pub fn run(args: crate::cli::ItemFinalizeArgs, board_arg: Option<&str>) -> anyhow::Result<()> {
    match args.command {
        FinalizeCommand::Start(args) => start(args, board_arg),
        FinalizeCommand::Finish(args) => finish(args, board_arg),
        FinalizeCommand::Fail(args) => fail(args, board_arg),
        FinalizeCommand::Cancel(args) => cancel(args, board_arg),
        FinalizeCommand::Show(args) => show(args, board_arg),
    }
}

fn start(args: FinalizeStartArgs, board_arg: Option<&str>) -> anyhow::Result<()> {
    let mut store = Store::open_default().context("open scrum database")?;
    let board = resolve_board(&mut store, board_arg)?.board;
    let item = store
        .get_item(board.id, &args.key)?
        .ok_or_else(|| anyhow!("item not found: {}", args.key))?;
    let config = Config::load();
    let agent_kind = args
        .agent
        .or_else(|| config.finalize.agent().map(str::to_string))
        .ok_or_else(|| {
            anyhow!(
                "finalize is disabled; set [finalize] agent in the plugin config, or pass --agent"
            )
        })?;
    let agent_args = if args.agent_args.is_empty() {
        config.agent_args_for(&agent_kind)
    } else {
        args.agent_args.clone()
    };

    let mut outcome = request_finalize(
        &mut store,
        &board,
        &item,
        &config.finalize,
        &FinalizeOptions {
            agent_kind,
            agent_args,
            dry_run: args.dry_run,
            language: config.agent_language(),
        },
    )?
    .ok_or_else(|| {
        anyhow!(
            "{} has no worktree or Herdr link to finalize; move it to Done directly",
            item.key
        )
    })?;

    if !outcome.dry_run {
        outcome.prompt.clear();
    }

    if args.json {
        println!("{}", serde_json::to_string_pretty(&outcome)?);
        return Ok(());
    }
    if outcome.dry_run {
        println!("dry run for finalize of {} (no changes)", outcome.key);
        println!("finalizer: {}", outcome.agent_name);
        if let Some(branch) = &outcome.branch {
            println!("branch:    {branch}");
        }
        println!("prompt:\n{}", outcome.prompt);
        return Ok(());
    }

    println!(
        "finalize started for {} as {}",
        outcome.key, outcome.agent_name
    );
    println!("the item stays in Review until `item finalize finish` succeeds");
    if let Some(branch) = &outcome.branch {
        println!("branch:    {branch}");
    }
    if let Some(path) = &outcome.worktree_path {
        println!("worktree:  {path}");
    }
    println!(
        "workspace: {}",
        outcome.workspace_id.as_deref().unwrap_or("-")
    );
    println!("tab:       {}", outcome.tab_id.as_deref().unwrap_or("-"));
    println!("pane:      {}", outcome.pane_id.as_deref().unwrap_or("-"));
    Ok(())
}

fn finish(args: FinalizeFinishArgs, board_arg: Option<&str>) -> anyhow::Result<()> {
    let mut store = Store::open_default().context("open scrum database")?;
    let board = resolve_board(&mut store, board_arg)?.board;
    let item = store
        .get_item(board.id, &args.key)?
        .ok_or_else(|| anyhow!("item not found: {}", args.key))?;

    let outcome = finish_finalize(&mut store, &board, &item, &args.token, args.note.as_deref())
        .context("finish finalize")?;
    let herdr = Herdr::new();
    refresh_item_badges(&herdr, &store, &outcome.item);
    refresh_workspace_summary(&herdr, &store, &board);

    if args.json {
        println!("{}", serde_json::to_string_pretty(&outcome)?);
        return Ok(());
    }
    println!("{} merged and finalized; moved to Done", outcome.item.key);
    if let Some(note) = &outcome.finalize.note {
        println!("note: {note}");
    }
    for warning in &outcome.warnings {
        eprintln!("warning: {warning}");
    }
    Ok(())
}

fn fail(args: FinalizeFailArgs, board_arg: Option<&str>) -> anyhow::Result<()> {
    let mut store = Store::open_default().context("open scrum database")?;
    let board = resolve_board(&mut store, board_arg)?.board;
    let finalize = store.fail_finalize(board.id, &args.key, &args.token, args.note.as_deref())?;
    if args.json {
        println!("{}", serde_json::to_string_pretty(&finalize)?);
        return Ok(());
    }
    println!("{} finalize failed; the item stays in Review", args.key);
    if let Some(note) = &finalize.note {
        println!("note: {note}");
    }
    Ok(())
}

fn cancel(args: FinalizeCancelArgs, board_arg: Option<&str>) -> anyhow::Result<()> {
    let mut store = Store::open_default().context("open scrum database")?;
    let board = resolve_board(&mut store, board_arg)?.board;
    let finalize = store.cancel_finalize(board.id, &args.key, args.note.as_deref())?;
    if args.json {
        println!("{}", serde_json::to_string_pretty(&finalize)?);
        return Ok(());
    }
    println!("cancelled the pending finalize for {}", args.key);
    if let Some(note) = &finalize.note {
        println!("note: {note}");
    }
    Ok(())
}

fn show(args: FinalizeShowArgs, board_arg: Option<&str>) -> anyhow::Result<()> {
    let mut store = Store::open_default().context("open scrum database")?;
    let board = resolve_board(&mut store, board_arg)?.board;
    let item = store
        .get_item(board.id, &args.key)?
        .ok_or_else(|| anyhow!("item not found: {}", args.key))?;
    let finalizes = store.finalizes_for_item(item.id)?;
    let current = finalizes.last().cloned();

    if args.json {
        println!(
            "{}",
            serde_json::to_string_pretty(&serde_json::json!({
                "item": item,
                "current": current,
                "finalizes": finalizes,
            }))?
        );
        return Ok(());
    }

    println!("{} {} · {}", item.key, item.title, item.status.label());
    if finalizes.is_empty() {
        println!("no finalize rounds");
        return Ok(());
    }
    for finalize in &finalizes {
        print_finalize(finalize);
    }
    Ok(())
}

fn print_finalize(finalize: &ItemFinalize) {
    println!(
        "  #{} {} · {} · {}",
        finalize.id,
        finalize.state.label(),
        finalize.agent,
        finalize.requested_at
    );
    if let Some(branch) = &finalize.head_ref {
        println!(
            "     branch: {} -> {}",
            branch,
            finalize.base_ref.as_deref().unwrap_or("-")
        );
    }
    if let Some(path) = &finalize.worktree_path {
        println!("     worktree: {path}");
    }
    if let Some(note) = &finalize.note {
        println!("     note: {note}");
    }
    if let Some(finished) = &finalize.finished_at {
        println!("     finished: {finished}");
    }
}
