//! `item finalize`: accepting an item in Review, and what its Finalizer reports about the merge.

use anyhow::{Context, anyhow};

use crate::cli::{
    FinalizeCancelArgs, FinalizeCommand, FinalizeContinueArgs, FinalizeFailArgs,
    FinalizeFinishArgs, FinalizePrepareArgs, FinalizeShowArgs, FinalizeStartArgs,
};
use crate::commands::agent_test;
use crate::commands::context::{Ctx, look_up_board, open_board, resolve_board};
use crate::commands::item::warn_left_open;
use crate::commands::refusal::{waiting_command, waiting_commands_in};
use crate::commands::sync::print_notices;
use crate::config::{AgentRole, Config};
use crate::domain::{
    AutoReviewStep, Board, ChosenAgent, ExtraChanges, Item, ItemFinalize, MergeAhead, ShownItem,
};
use crate::herdr::Herdr;
use crate::output;
use crate::service::auto_review::fail_merge;
use crate::service::worktree::mode_of_the_work_in;
use crate::service::{
    FinalizeOptions, Merge, MoveOutcome, Undelivered, announce, cancel_merge, finish_finalize,
    merge_queue, prepare_ahead, queue, refresh_item_badges, refresh_workspace_summary,
    removed_checkouts, request_merge,
};
use crate::store::{Store, Tester};

pub fn run(args: crate::cli::ItemFinalizeArgs, ctx: Ctx<'_>) -> anyhow::Result<()> {
    match args.command {
        FinalizeCommand::Start(args) => start(args, ctx),
        FinalizeCommand::Test(args) => agent_test::run(args, Tester::Finalizer, ctx),
        FinalizeCommand::Finish(args) => finish(args, ctx),
        FinalizeCommand::Fail(args) => fail(args, ctx),
        FinalizeCommand::Cancel(args) => cancel(args, ctx),
        FinalizeCommand::Show(args) => show(args, ctx),
        FinalizeCommand::Continue(args) => go_on(args, ctx),
        FinalizeCommand::Prepare(args) => prepare(args, ctx),
        FinalizeCommand::CleanUp => clean_up(),
    }
}

fn start(args: FinalizeStartArgs, ctx: Ctx<'_>) -> anyhow::Result<()> {
    let (mut store, board) = open_board(ctx, args.dry_run)?;
    let item = store
        .get_item(board.id, &args.key)?
        .ok_or_else(|| anyhow!("item not found: {}", args.key))?;
    let config = ctx.config;
    let disabled = || {
        anyhow!("finalize is disabled; set [finalize] agent in the plugin config, or pass --agent")
    };
    let chosen = if args.agent.is_some() || !args.agent_args.is_empty() {
        let kind = args.agent;
        let kind = kind.or_else(|| config.finalize_for(&board.slug).agent);
        let kind = kind.ok_or_else(disabled)?;
        let args = if args.agent_args.is_empty() {
            config.agent_args_for(&kind, AgentRole::Finalizer)
        } else {
            args.agent_args
        };
        Some(ChosenAgent { kind, args })
    } else {
        None
    };
    let options = FinalizeOptions::from_config(config, &board, chosen).ok_or_else(disabled)?;
    let options = FinalizeOptions {
        dry_run: args.dry_run,
        ..options
    };

    let mut moved = MoveOutcome::default();
    let merge = request_merge(&mut store, &board, config, &item, &options, &mut moved)
        .map_err(|error| waiting_command(error, &args.key))?;
    for warning in &moved.warnings {
        eprintln!("warning: {warning}");
    }
    let mut outcome = match merge {
        Some(Merge::Started(outcome)) => outcome,
        Some(Merge::Queued(queued)) => {
            print_queued(&item.key, &queued, args.json)?;
            print_notices(&moved.review_notices, None, args.json);
            return Ok(());
        }
        None => {
            return Err(anyhow!(
                "{} has no worktree or Herdr link to finalize; move it to Done directly",
                item.key
            ));
        }
    };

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

/// Say that an accepted item waits for its turn to be merged.
fn print_queued(key: &str, queued: &ItemFinalize, json: bool) -> anyhow::Result<()> {
    if json {
        let payload = serde_json::json!({ "key": key, "finalize": queued });
        println!("{}", serde_json::to_string_pretty(&payload)?);
        return Ok(());
    }
    println!("{key} is accepted; {}", queued.standing());
    println!("its finalizer starts by itself; `item finalize cancel {key}` keeps it in Review");
    Ok(())
}

/// What the tab of an item in the Merge Queue runs once it is its turn.
fn go_on(args: FinalizeContinueArgs, ctx: Ctx<'_>) -> anyhow::Result<()> {
    let mut store = Store::open_default().context("open scrum database")?;
    let board = resolve_board(&mut store, ctx)?.board;
    let out = &mut output::stdout();
    leave_worktree(&board);
    merge_queue::run_turn(&mut store, &board, ctx.config, &args.key, args.id, out)
}

/// What the tab of the next item in the Merge Queue runs that is Prepared Ahead.
fn prepare(args: FinalizePrepareArgs, ctx: Ctx<'_>) -> anyhow::Result<()> {
    let mut store = Store::open_default().context("open scrum database")?;
    let board = resolve_board(&mut store, ctx)?.board;
    let out = &mut output::stdout();
    leave_worktree(&board);
    prepare_ahead::run(&mut store, &board, ctx.config, &args.key, args.id, out)
}

/// Nobody waits for this or reads it, unless a human wants to know why something is still there.
fn clean_up() -> anyhow::Result<()> {
    let store = Store::open_default().context("open scrum database")?;
    for (path, is_gone) in removed_checkouts::delete(&store)? {
        match is_gone {
            true => println!("{}: deleted", path.display()),
            false => eprintln!("{}: some of it cannot be deleted", path.display()),
        }
    }
    Ok(())
}

/// This may run in the worktree that is about to be removed.
fn leave_worktree(board: &Board) {
    if let Some(repo) = &board.repo_root {
        let _ = std::env::set_current_dir(repo);
    }
}

fn finish(args: FinalizeFinishArgs, ctx: Ctx<'_>) -> anyhow::Result<()> {
    let mut store = Store::open_default().context("open scrum database")?;
    let board = resolve_board(&mut store, ctx)?.board;
    let item = store
        .get_item(board.id, &args.key)?
        .ok_or_else(|| anyhow!("item not found: {}", args.key))?;

    let (token, note) = (&args.token, args.note.as_deref());
    if let Some(ahead) = prepare_ahead::report_ready(&mut store, &board, &item, token, note)? {
        let what = "is prepared ahead; it is merged by itself once";
        return say_reported(&store, &item, &ahead, what, args.json);
    }

    leave_worktree(&board);
    let finished = finish_finalize(&mut store, &board, ctx.config, &item, token, note);
    let herdr = Herdr::new();
    let outcome = match finished {
        Ok(outcome) => outcome,
        Err(error) => {
            // The merge may have been refused for good.
            merge_next(&mut store, &herdr, &board, ctx.config, args.json);
            announce_failure(&store, &board, ctx.config);
            return Err(error).context("finish finalize");
        }
    };
    let mode = mode_of_the_work_in(&store, &board, ctx.config, &outcome.item);
    refresh_item_badges(&herdr, &store, &outcome.item, mode);
    let mode = ctx.config.workspace_mode_for(&board.slug);
    refresh_workspace_summary(&herdr, &store, &board, mode);

    if args.json {
        println!("{}", serde_json::to_string_pretty(&outcome)?);
    } else {
        println!("{} merged and finalized; moved to Done", outcome.item.key);
        if let Some(note) = &outcome.finalize.note {
            println!("note: {}", waiting_commands_in(note, &outcome.item.key));
        }
        for extra in &outcome.extra_changes {
            println!("{}", extra.note());
        }
        for warning in &outcome.warnings {
            eprintln!("warning: {warning}");
        }
    }

    merge_next(&mut store, &herdr, &board, ctx.config, args.json);

    // Nothing may follow this: when the finalizer runs in that workspace, Herdr
    // kills it together with this command.
    if let Some(warning) = outcome.close(&board) {
        eprintln!("warning: {warning}");
    }
    Ok(())
}

/// Say what a Finalizer has reported that prepares an item ahead.
fn say_reported(
    store: &Store,
    item: &Item,
    ahead: &MergeAhead,
    what: &str,
    json: bool,
) -> anyhow::Result<()> {
    if json {
        let round = store.finalize_by_id(ahead.finalize_id)?;
        println!("{}", serde_json::to_string_pretty(&round)?);
        return Ok(());
    }
    println!("{} {what} {} is merged", item.key, ahead.after);
    println!("there is nothing left to do here");
    Ok(())
}

/// This merge may be over, and the next item in the Merge Queue gets its turn. If the
/// sandbox of the Finalizer keeps it from Herdr, that is up to the next sync.
fn merge_next(store: &mut Store, herdr: &Herdr, board: &Board, config: &Config, json: bool) {
    let next = queue::advance(store, herdr, board, config);
    for warning in &next.warnings {
        eprintln!("warning: {warning}");
    }
    print_notices(&next.notices, None, json);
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
    let (token, note, needs_rework) = (&args.token, args.note.as_deref(), args.needs_rework);
    let ahead = prepare_ahead::report_failed(&mut store, &board, &item, token, note, needs_rework)?;
    if let Some(ahead) = ahead {
        let what = "could not be prepared ahead; that only counts once";
        return say_reported(&store, &item, &ahead, what, args.json);
    }
    let failed = fail_merge(
        &mut store,
        &Herdr::new(),
        &board,
        ctx.config,
        &item,
        token,
        note,
        needs_rework,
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
            println!("note: {}", waiting_commands_in(note, &item.key));
        }
    }
    print_notices(&failed.progress.notices, None, args.json);
    Ok(())
}

fn cancel(args: FinalizeCancelArgs, ctx: Ctx<'_>) -> anyhow::Result<()> {
    let mut store = Store::open_default().context("open scrum database")?;
    let board = resolve_board(&mut store, ctx)?.board;
    let note = args.note.as_deref();
    let (finalize, next) = cancel_merge(&mut store, &board, ctx.config, &args.key, note)?;
    for warning in &next.warnings {
        eprintln!("warning: {warning}");
    }
    if args.json {
        println!("{}", serde_json::to_string_pretty(&finalize)?);
    } else if finalize.agent.is_empty() {
        println!("{} is out of the merge queue; it stays in Review", args.key);
    } else {
        println!("cancelled the pending finalize for {}", args.key);
    }
    if let Some(note) = finalize.note.as_ref().filter(|_| !args.json) {
        println!("note: {}", waiting_commands_in(note, &args.key));
    }
    print_notices(&next.notices, None, args.json);
    Ok(())
}

fn show(args: FinalizeShowArgs, ctx: Ctx<'_>) -> anyhow::Result<()> {
    let (store, board) = look_up_board(ctx)?;
    let item = store
        .get_item(board.id, &args.key)?
        .ok_or_else(|| anyhow!("item not found: {}", args.key))?;
    let finalizes = store.finalizes_for_item(item.id)?;
    let current = finalizes.last().cloned();
    let events = store.events_for_item(item.id)?;
    let extra_changes = ExtraChanges::in_history(&events);

    if args.json {
        println!(
            "{}",
            serde_json::to_string_pretty(&serde_json::json!({
                "item": ShownItem(&item),
                "current": current,
                "finalizes": finalizes,
                "extra_changes": extra_changes,
            }))?
        );
        return Ok(());
    }

    println!("{} {} · {}", item.key, item.title, item.column().label());
    if finalizes.is_empty() {
        println!("no finalize rounds");
        return Ok(());
    }
    for finalize in &finalizes {
        print_finalize(finalize, &item.key);
    }
    for extra in extra_changes {
        println!("  {}", extra.note());
    }
    Ok(())
}

fn print_finalize(finalize: &ItemFinalize, key: &str) {
    println!(
        "  #{} {} · {} · {}",
        finalize.id,
        finalize.standing(),
        // It has none before its turn.
        Some(finalize.agent.as_str())
            .filter(|agent| !agent.is_empty())
            .unwrap_or("-"),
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
    if let Some(ahead) = finalize.waits_prepared() {
        println!(
            "     prepared by {} since {}",
            ahead.agent.as_deref().unwrap_or("-"),
            ahead.started_at
        );
        if let Some(note) = &ahead.note {
            println!("     note: {}", waiting_commands_in(note, key));
        }
    }
    if finalize.has_stopped() {
        println!("     note: {}", finalize.stopped_because());
    }
    if let Some(note) = &finalize.note {
        println!("     note: {}", waiting_commands_in(note, key));
    }
    if let Some(finished) = &finalize.finished_at {
        println!("     finished: {finished}");
    }
}
