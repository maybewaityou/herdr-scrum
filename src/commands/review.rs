use anyhow::{Context, anyhow};

use crate::cli::{
    ReviewCancelArgs, ReviewCommand, ReviewFinishArgs, ReviewShowArgs, ReviewStartArgs,
    ReviewVerdictArg,
};
use crate::commands::context::resolve_board;
use crate::config::Config;
use crate::domain::{ItemReview, ReviewVerdict, Status};
use crate::herdr::Herdr;
use crate::service::{
    FinalizeOptions, ReviewOptions, refresh_after_link_change, refresh_item_badges,
    refresh_workspace_summary, release_managed_tab, request_finalize, request_review,
};
use crate::store::Store;

pub fn run(args: crate::cli::ItemReviewArgs, board_arg: Option<&str>) -> anyhow::Result<()> {
    match args.command {
        ReviewCommand::Start(args) => start(args, board_arg),
        ReviewCommand::Finish(args) => finish(args, board_arg),
        ReviewCommand::Cancel(args) => cancel(args, board_arg),
        ReviewCommand::Show(args) => show(args, board_arg),
    }
}

fn start(args: ReviewStartArgs, board_arg: Option<&str>) -> anyhow::Result<()> {
    let mut store = Store::open_default().context("open scrum database")?;
    let board = resolve_board(&mut store, board_arg)?.board;
    let item = store
        .get_item(board.id, &args.key)?
        .ok_or_else(|| anyhow!("item not found: {}", args.key))?;

    let config = Config::load();
    let agent_kind = args.agent.unwrap_or_else(|| config.review_agent_kind());
    let agent_args = if args.agent_args.is_empty() {
        config.agent_args_for(&agent_kind)
    } else {
        args.agent_args.clone()
    };

    let mut outcome = request_review(
        &mut store,
        &board,
        &item,
        &ReviewOptions {
            agent_kind,
            agent_args,
            dry_run: args.dry_run,
            workspace_mode: config.workspace_mode(),
            language: config.agent_language(),
        },
    )?;

    // The brief carries the one-time token. Only a dry run prints it; a real
    // review start must not leak it through `--json` output.
    if !outcome.dry_run {
        outcome.prompt.clear();
    }

    if args.json {
        println!("{}", serde_json::to_string_pretty(&outcome)?);
        return Ok(());
    }

    if outcome.dry_run {
        println!("dry run for review of {} (no changes)", outcome.key);
        println!("reviewer: {}", outcome.agent_name);
        println!("mode:     {}", outcome.workspace_mode);
        if let Some(warning) = &outcome.warning {
            println!("warning:  {warning}");
        }
        if let Some(branch) = &outcome.branch {
            println!("branch:   {branch}");
        }
        println!("prompt:\n{}", outcome.prompt);
        return Ok(());
    }

    println!(
        "requested review for {} as {}",
        outcome.key, outcome.agent_name
    );
    println!("mode:      {}", outcome.workspace_mode);
    if let Some(warning) = &outcome.warning {
        println!("warning:   {warning}");
    }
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
    println!("the reviewer records its verdict with `item review finish`");
    Ok(())
}

fn finish(args: ReviewFinishArgs, board_arg: Option<&str>) -> anyhow::Result<()> {
    let mut store = Store::open_default().context("open scrum database")?;
    let board = resolve_board(&mut store, board_arg)?.board;
    let config = Config::load();
    let verdict: ReviewVerdict = match args.verdict {
        ReviewVerdictArg::Approved => ReviewVerdict::Approved,
        ReviewVerdictArg::Rejected => ReviewVerdict::Rejected,
    };

    let finalize_enabled = config.finalize.agent().is_some();
    // A configured finalizer owns the Review -> Done transition, so record the
    // approval without auto-done and start it below.
    let auto_done_now = config.review.auto_done && !finalize_enabled;
    let before = store
        .get_item(board.id, &args.key)?
        .ok_or_else(|| anyhow!("item not found: {}", args.key))?;
    let mut outcome = store
        .finish_review(
            board.id,
            &args.key,
            verdict,
            args.note.as_deref(),
            &args.token,
            auto_done_now,
        )
        .context("record review verdict")?;

    let herdr = Herdr::new();
    let mut surfaces_released = false;
    if outcome.item.status == Status::Done {
        // auto-done accepted the item inside `finish_review`; the link it just
        // cleared still names the implementation tab that must be closed.
        refresh_after_link_change(&herdr, &store, &before, &outcome.item);
        release_managed_tab(&herdr, &store, &before);
        surfaces_released = true;
    }

    let mut finalize_started = None;
    if verdict == ReviewVerdict::Approved && config.review.auto_done && finalize_enabled {
        let agent_kind = config
            .finalize
            .agent()
            .expect("finalize_enabled checked")
            .to_string();
        let agent_args = config.agent_args_for(&agent_kind);
        let mut started = request_finalize(
            &mut store,
            &board,
            &outcome.item,
            &config.finalize,
            &FinalizeOptions {
                agent_kind,
                agent_args,
                dry_run: false,
                language: config.agent_language(),
            },
        )?;
        match started.as_mut() {
            Some(started) => {
                // Never serialize the one-time token.
                started.prompt.clear();
                finalize_started = Some(started.clone());
            }
            None => {
                let moved = store.move_item(board.id, &args.key, Status::Done)?;
                refresh_after_link_change(&herdr, &store, &outcome.item, &moved);
                release_managed_tab(&herdr, &store, &outcome.item);
                outcome.item = moved;
                surfaces_released = true;
            }
        }
    }

    if surfaces_released {
        refresh_workspace_summary(&herdr, &store, &board);
    }
    refresh_item_badges(&herdr, &store, &outcome.item);

    if args.json {
        match &finalize_started {
            Some(started) => println!(
                "{}",
                serde_json::to_string_pretty(&serde_json::json!({
                    "review": outcome.review,
                    "item": outcome.item,
                    "finalize_started": true,
                    "finalize": started,
                }))?
            ),
            None => println!("{}", serde_json::to_string_pretty(&outcome)?),
        }
        return Ok(());
    }

    if let Some(started) = &finalize_started {
        println!(
            "{} review approved; finalize started as {} (item stays in Review until `item finalize finish`)",
            outcome.item.key, started.agent_name
        );
    } else {
        match (verdict, outcome.item.status) {
            (ReviewVerdict::Approved, Status::Done) => {
                println!("{} review approved; item moved to Done", outcome.item.key)
            }
            (ReviewVerdict::Approved, _) => println!(
                "{} review approved; item stays in Review (accept with `item move {} done`)",
                outcome.item.key, outcome.item.key
            ),
            (ReviewVerdict::Rejected, _) => println!(
                "{} review rejected; item stays in Review (move it to in-progress to request changes)",
                outcome.item.key
            ),
        }
    }
    if let Some(note) = &outcome.review.note {
        println!("note: {note}");
    }
    Ok(())
}

fn cancel(args: ReviewCancelArgs, board_arg: Option<&str>) -> anyhow::Result<()> {
    let mut store = Store::open_default().context("open scrum database")?;
    let board = resolve_board(&mut store, board_arg)?.board;
    let review = store.cancel_review(board.id, &args.key, args.note.as_deref())?;

    if args.json {
        println!("{}", serde_json::to_string_pretty(&review)?);
        return Ok(());
    }
    println!("cancelled the pending review for {}", args.key);
    if let Some(note) = &review.note {
        println!("note: {note}");
    }
    Ok(())
}

fn show(args: ReviewShowArgs, board_arg: Option<&str>) -> anyhow::Result<()> {
    let mut store = Store::open_default().context("open scrum database")?;
    let board = resolve_board(&mut store, board_arg)?.board;
    let item = store
        .get_item(board.id, &args.key)?
        .ok_or_else(|| anyhow!("item not found: {}", args.key))?;
    let reviews = store.reviews_for_item(item.id)?;
    // `current` follows the board/UI semantics: while the item is in Review it
    // is the round of this visit (or none), not a superseded earlier verdict.
    // `reviews` still carries every round as history.
    let current = store.current_review(item.id)?;

    if args.json {
        println!(
            "{}",
            serde_json::to_string_pretty(&serde_json::json!({
                "item": item,
                "current": current,
                "reviews": reviews,
            }))?
        );
        return Ok(());
    }

    println!("{} {} · {}", item.key, item.title, item.status.label());
    if reviews.is_empty() {
        println!("no review rounds");
        return Ok(());
    }
    for review in &reviews {
        print_review(review);
    }
    Ok(())
}

fn print_review(review: &ItemReview) {
    println!(
        "  #{} {} · {} · {}",
        review.id,
        review.state.label(),
        review.reviewer_agent,
        review.requested_at
    );
    if let Some(note) = &review.note {
        println!("     note: {note}");
    }
    if let Some(finished) = &review.finished_at {
        println!("     finished: {finished}");
    }
}
