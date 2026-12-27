use std::path::Path;

use anyhow::{Context, anyhow};

use crate::cli::{
    FinalizeCancelArgs, FinalizeCommand, FinalizeFailArgs, FinalizeFinishArgs, FinalizeShowArgs,
    FinalizeStartArgs,
};
use crate::commands::context::{Ctx, resolve_board};
use crate::commands::item::warn_left_open;
use crate::commands::sync::print_notices;
use crate::config::Config;
use crate::domain::{AutoReviewStep, Board, ItemFinalize};
use crate::herdr::Herdr;
use crate::service::auto_review::fail_merge;
use crate::service::{
    FinalizeOptions, Undelivered, announce, cancel_merge, close_workspace, finish_finalize,
    refresh_item_badges, refresh_workspace_summary, request_finalize,
};
use crate::store::Store;

pub fn run(args: crate::cli::ItemFinalizeArgs, ctx: Ctx<'_>) -> anyhow::Result<()> {
    match args.command {
        FinalizeCommand::Start(args) => start(args, ctx),
        FinalizeCommand::Finish(args) => finish(args, ctx),
        FinalizeCommand::Fail(args) => fail(args, ctx),
        FinalizeCommand::Cancel(args) => cancel(args, ctx),
        FinalizeCommand::Show(args) => show(args, ctx),
    }
}

fn start(args: FinalizeStartArgs, ctx: Ctx<'_>) -> anyhow::Result<()> {
    let mut store = Store::open_default().context("open scrum database")?;
    let board = resolve_board(&mut store, ctx)?.board;
    let item = store
        .get_item(board.id, &args.key)?
        .ok_or_else(|| anyhow!("item not found: {}", args.key))?;
    let config = ctx.config;
    let settings = config.finalize_for(&board.slug);
    let agent_kind = args
        .agent
        .or_else(|| settings.agent.clone())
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
        &settings,
        &FinalizeOptions {
            agent_kind,
            agent_args,
            dry_run: args.dry_run,
            language: config.agent_language(),
            auto_review: None,
            returns_unmerged: false,
            dod: config.dod_for(&board.slug).items.clone(),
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
    warn_left_open(&outcome.left_open);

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

fn finish(args: FinalizeFinishArgs, ctx: Ctx<'_>) -> anyhow::Result<()> {
    let mut store = Store::open_default().context("open scrum database")?;
    let board = resolve_board(&mut store, ctx)?.board;
    let item = store
        .get_item(board.id, &args.key)?
        .ok_or_else(|| anyhow!("item not found: {}", args.key))?;

    // The finalizer runs this in the worktree that is about to be removed.
    if let Some(repo) = &board.repo_root {
        let _ = std::env::set_current_dir(repo);
    }
    let finished = finish_finalize(
        &mut store,
        &board,
        &item,
        &args.token,
        args.note.as_deref(),
        &ctx.config.finalize_for(&board.slug).merge_args,
    );
    let outcome = finished
        // The merge may have been refused for good.
        .inspect_err(|_| announce_failure(&store, &board, ctx.config))
        .context("finish finalize")?;
    let herdr = Herdr::new();
    let mode = ctx.config.workspace_mode_for(&board.slug);
    refresh_item_badges(&herdr, &store, &outcome.item, mode);
    refresh_workspace_summary(&herdr, &store, &board, mode);

    if args.json {
        println!("{}", serde_json::to_string_pretty(&outcome)?);
    } else {
        println!("{} merged and finalized; moved to Done", outcome.item.key);
        if let Some(note) = &outcome.finalize.note {
            println!("note: {note}");
        }
        for warning in &outcome.warnings {
            eprintln!("warning: {warning}");
        }
    }

    // Nothing may follow this: when the finalizer runs in that workspace, Herdr
    // kills it together with this command.
    if let Some(workspace) = &outcome.worktree_workspace
        && let Err(error) =
            close_workspace(&herdr, workspace, board.repo_root.as_deref().map(Path::new))
    {
        eprintln!("warning: close workspace {workspace}: {error}");
    }
    Ok(())
}

/// The sandbox of a Finalizer may not let it notify anybody.
fn announce_failure(store: &Store, board: &Board, config: &Config) {
    for warning in announce(store, board, config, Undelivered::LeaveToSync) {
        eprintln!("warning: {warning}");
    }
}

fn fail(args: FinalizeFailArgs, ctx: Ctx<'_>) -> anyhow::Result<()> {
    let mut store = Store::open_default().context("open scrum database")?;
    let board = resolve_board(&mut store, ctx)?.board;
    let item = store
        .get_item(board.id, &args.key)?
        .ok_or_else(|| anyhow!("item not found: {}", args.key))?;
    let failed = fail_merge(
        &mut store,
        &Herdr::new(),
        &board,
        ctx.config,
        &item,
        &args.token,
        args.note.as_deref(),
        args.needs_rework,
    )?;
    for warning in &failed.progress.warnings {
        eprintln!("warning: {warning}");
    }
    announce_failure(&store, &board, ctx.config);

    let step = failed.next.as_ref().map(|review| review.step);
    if args.needs_rework && step.is_none() {
        eprintln!(
            "warning: --needs-rework ignored: a human accepted {}, or Automatic Review is off",
            item.key
        );
    }
    let finalize = &failed.finalize;
    if args.json {
        println!("{}", serde_json::to_string_pretty(finalize)?);
    } else {
        let next = match step {
            Some(AutoReviewStep::Returning) => "Automatic Review returns the item for Rework",
            _ => "the item stays in Review",
        };
        println!("{} finalize failed; {next}", item.key);
        if let Some(note) = &finalize.note {
            println!("note: {note}");
        }
    }
    print_notices(&failed.progress.notices, None, args.json);
    Ok(())
}

fn cancel(args: FinalizeCancelArgs, ctx: Ctx<'_>) -> anyhow::Result<()> {
    let mut store = Store::open_default().context("open scrum database")?;
    let board = resolve_board(&mut store, ctx)?.board;
    let finalize = cancel_merge(&mut store, &board, &args.key, args.note.as_deref())?;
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

fn show(args: FinalizeShowArgs, ctx: Ctx<'_>) -> anyhow::Result<()> {
    let mut store = Store::open_default().context("open scrum database")?;
    let board = resolve_board(&mut store, ctx)?.board;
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
        finalize.label(),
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
    if finalize.has_stopped() {
        println!("     note: {}", finalize.stopped_because());
    }
    if let Some(note) = &finalize.note {
        println!("     note: {note}");
    }
    if let Some(finished) = &finalize.finished_at {
        println!("     finished: {finished}");
    }
}
