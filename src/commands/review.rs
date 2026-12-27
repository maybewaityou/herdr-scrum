use anyhow::{Context, anyhow};

use crate::cli::{
    ReviewCancelArgs, ReviewCommand, ReviewFinishArgs, ReviewShowArgs, ReviewStartArgs,
    ReviewVerdictArg,
};
use crate::commands::context::{Ctx, resolve_board};
use crate::commands::sync::print_notices;
use crate::config::DodConfig;
use crate::domain::{
    Acceptance, Enforce, EntryVerdict, EventKind, ItemReview, ReviewVerdict, Status, hanging,
    parse_dod_verdicts,
};
use crate::herdr::{Herdr, own_pane_id};
use crate::service::auto_review;
use crate::service::moves::apply_link_side_effects;
use crate::service::{
    MoveOptions, ReviewOptions, Undelivered, announce, move_one, refresh_item_badges,
    refresh_workspace_summary, request_review,
};
use crate::store::{EntryVerdicts, Store};

pub fn run(args: crate::cli::ItemReviewArgs, ctx: Ctx<'_>) -> anyhow::Result<()> {
    match args.command {
        ReviewCommand::Start(args) => start(args, ctx),
        ReviewCommand::Finish(args) => finish(args, ctx),
        ReviewCommand::Cancel(args) => cancel(args, ctx),
        ReviewCommand::Show(args) => show(args, ctx),
        ReviewCommand::Continue(args) => {
            let mut store = Store::open_default().context("open scrum database")?;
            let board = resolve_board(&mut store, ctx)?.board;
            let out = &mut std::io::stdout();
            auto_review::run_steps(&mut store, &board, ctx.config, &args.key, args.id, out)
        }
    }
}

fn start(args: ReviewStartArgs, ctx: Ctx<'_>) -> anyhow::Result<()> {
    let mut store = Store::open_default().context("open scrum database")?;
    let board = resolve_board(&mut store, ctx)?.board;
    let item = store
        .get_item(board.id, &args.key)?
        .ok_or_else(|| anyhow!("item not found: {}", args.key))?;

    let mut options = ReviewOptions::from_config(ctx.config, &board, args.agent);
    options.dry_run = args.dry_run;
    if !args.agent_args.is_empty() {
        options.agent_args = args.agent_args;
    }
    let mut outcome = request_review(&mut store, &board, &item, &options)?;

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

fn finish(args: ReviewFinishArgs, ctx: Ctx<'_>) -> anyhow::Result<()> {
    let mut store = Store::open_default().context("open scrum database")?;
    let board = resolve_board(&mut store, ctx)?.board;
    let config = ctx.config;
    let verdict: ReviewVerdict = match args.verdict {
        ReviewVerdictArg::Approved => ReviewVerdict::Approved,
        ReviewVerdictArg::Rejected => ReviewVerdict::Rejected,
    };

    let before = store
        .get_item(board.id, &args.key)?
        .ok_or_else(|| anyhow!("item not found: {}", args.key))?;

    let mut warnings = Vec::new();
    let acceptance = Acceptance::read(before.acceptance.as_deref(), &[]);
    let criteria = match &args.criteria_json {
        Some(_) if acceptance.is_empty() => {
            warnings.push(format!(
                "--criteria-json ignored: {} has no acceptance criteria",
                before.key
            ));
            Vec::new()
        }
        Some(raw) => acceptance
            .parse_verdicts(raw)
            .map_err(|error| anyhow!(error))?,
        None => Vec::new(),
    };
    if verdict == ReviewVerdict::Approved
        && let Some(problem) =
            Acceptance::read(before.acceptance.as_deref(), &criteria).approval_problem()
    {
        return Err(anyhow!("{problem}; the verdict was not recorded"));
    }

    let dod = config.dod_for(&board.slug);
    let dod_verdicts = match &args.dod_json {
        Some(raw) if dod.is_empty() => {
            warnings.push(format!(
                "--dod-json ignored: no Definition of Done is configured ({} bytes)",
                raw.len()
            ));
            Vec::new()
        }
        Some(raw) => parse_dod_verdicts(raw, &dod.items).map_err(|error| anyhow!(error))?,
        None => Vec::new(),
    };
    if let Some(problem) = dod_coverage_problem(dod, verdict, &dod_verdicts) {
        if dod.enforce == Enforce::Block {
            return Err(anyhow!("{problem}; the verdict was not recorded"));
        }
        warnings.push(problem);
    }

    // Auto-done goes through the shared move service so the DoD gate and the
    // finalizer apply exactly as they do for a human accept. The store only
    // performs the move itself when neither gate exists.
    let gated = config.finalize_for(&board.slug).agent.is_some()
        || dod.enforce != Enforce::Off && !dod.is_empty();
    let auto_done = config.review_for(&board.slug).auto_done;
    let auto_done_now = auto_done && !gated;
    let automatic = auto_review::awaits_verdict(&store, config, &board, &before)?;
    let mut outcome = store
        .finish_review(
            board.id,
            &args.key,
            verdict,
            args.note.as_deref(),
            &args.token,
            auto_done_now,
            EntryVerdicts {
                criteria: &criteria,
                dod: &dod_verdicts,
            },
        )
        .context("record review verdict")?;

    let herdr = Herdr::new();
    let mode = ctx.config.workspace_mode_for(&board.slug);
    if outcome.item.status == Status::Done {
        // auto-done accepted the item inside `finish_review`; the link it just
        // cleared still names the implementation tab that must be closed.
        apply_link_side_effects(&herdr, &store, Some(&before), &outcome.item, mode);
        refresh_workspace_summary(&herdr, &store, &board, mode);
    }

    let mut finalize_started = None;
    let mut gate_error = None;
    if verdict == ReviewVerdict::Approved && auto_done && gated {
        match move_one(
            &mut store,
            &board,
            config,
            &args.key,
            Status::Done,
            MoveOptions::default(),
        ) {
            Ok(moved) => {
                warnings.extend(moved.warnings);
                finalize_started = moved.finalize_started;
                if let Some(item) = moved.items.into_iter().next() {
                    outcome.item = item;
                }
            }
            // The verdict is recorded either way; a failed gate only keeps
            // the item in Review for a human.
            Err(error) => {
                let why = format!("{error:#}");
                let kind = EventKind::AutoDoneFailed;
                store.record_item_event(board.id, &args.key, kind, Some(&why))?;
                gate_error = Some(why);
            }
        }
    }
    refresh_item_badges(&herdr, &store, &outcome.item, mode);
    let progress = auto_review::after_review(
        &mut store,
        &herdr,
        &board,
        config,
        &args.key,
        &outcome.review,
    )?;
    warnings.extend(progress.warnings);
    // The sandbox of a Reviewer may not let it notify anybody.
    let undelivered = announce(&store, &board, config, Undelivered::LeaveToSync);
    warnings.extend(undelivered);

    for warning in &warnings {
        eprintln!("warning: {warning}");
    }
    if let Some(error) = &gate_error {
        eprintln!("warning: auto-done did not run: {error}");
    }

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
        print_notices(&progress.notices, None, true);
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
            // Another process may be faster, and there is no notice then.
            (ReviewVerdict::Rejected, _) if automatic => println!(
                "{} review rejected; Automatic Review takes it from here",
                outcome.item.key
            ),
            (ReviewVerdict::Rejected, _) => println!(
                "{} review rejected; item stays in Review (a human can return it with `item rework`)",
                outcome.item.key
            ),
        }
    }
    if let Some(note) = &outcome.review.note {
        println!("note: {note}");
    }
    for entry in outcome.review.criteria.iter().chain(&outcome.review.dod) {
        let note = entry.note.as_deref();
        println!(
            "  {} {}{}",
            if entry.met { "[x]" } else { "[!]" },
            hanging(&entry.text, 6),
            note.map(|note| format!(" — {note}")).unwrap_or_default()
        );
    }
    print_notices(&progress.notices, None, false);
    Ok(())
}

/// Why a reviewer's DoD report is incomplete or inconsistent, if it is.
///
/// An approval must cover every configured entry and may not approve an entry
/// it marks unmet. A rejection may report any subset.
fn dod_coverage_problem(
    dod: &DodConfig,
    verdict: ReviewVerdict,
    verdicts: &[EntryVerdict],
) -> Option<String> {
    if dod.is_empty() || dod.enforce == Enforce::Off || verdict != ReviewVerdict::Approved {
        return None;
    }
    let missing: Vec<&str> = dod
        .items
        .iter()
        .filter(|item| !verdicts.iter().any(|verdict| verdict.text == item.text))
        .map(|item| item.text.as_str())
        .collect();
    if !missing.is_empty() {
        return Some(format!(
            "an approval must report every Definition of Done entry with --dod-json; missing: {}",
            missing.join(", ")
        ));
    }
    let unmet: Vec<&str> = verdicts
        .iter()
        .filter(|verdict| !verdict.met)
        .map(|verdict| verdict.text.as_str())
        .collect();
    if !unmet.is_empty() {
        return Some(format!(
            "the review approves an item whose Definition of Done is unmet: {}",
            unmet.join(", ")
        ));
    }
    None
}

fn cancel(args: ReviewCancelArgs, ctx: Ctx<'_>) -> anyhow::Result<()> {
    let mut store = Store::open_default().context("open scrum database")?;
    let board = resolve_board(&mut store, ctx)?.board;
    let caller_pane = own_pane_id();
    let review = store.cancel_review(
        board.id,
        &args.key,
        args.note.as_deref(),
        caller_pane.as_deref(),
    )?;
    let progress = auto_review::after_cancelled_review(
        &mut store,
        &Herdr::new(),
        &board,
        ctx.config,
        &args.key,
        &review,
        caller_pane.as_deref(),
    )?;
    let undelivered = announce(&store, &board, ctx.config, Undelivered::LeaveToSync);
    for warning in progress.warnings.iter().chain(&undelivered) {
        eprintln!("warning: {warning}");
    }

    if args.json {
        println!("{}", serde_json::to_string_pretty(&review)?);
    } else {
        println!("cancelled the pending review for {}", args.key);
        if let Some(note) = &review.note {
            println!("note: {note}");
        }
    }
    print_notices(&progress.notices, None, args.json);
    Ok(())
}

fn show(args: ReviewShowArgs, ctx: Ctx<'_>) -> anyhow::Result<()> {
    let mut store = Store::open_default().context("open scrum database")?;
    let board = resolve_board(&mut store, ctx)?.board;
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
