use anyhow::{Context, anyhow};

use crate::cli::{
    ReviewCancelArgs, ReviewCommand, ReviewFinishArgs, ReviewShowArgs, ReviewStartArgs,
    ReviewVerdictArg,
};
use crate::commands::context::{Ctx, resolve_board};
use crate::commands::follow_up::print_recorded;
use crate::commands::sync::print_notices;
use crate::config::DodConfig;
use crate::domain::{
    Acceptance, Enforce, EntryVerdict, ItemReview, ReviewState, ReviewVerdict, complete_verdicts,
    hanging, parse_dod_verdicts, short_commit,
};
use crate::herdr::{Herdr, own_pane_id};
use crate::service::auto_review;
use crate::service::{ReviewOptions, Undelivered, announce, refresh_item_badges, request_review};
use crate::store::{EntryVerdicts, Store, TakeOver};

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
    if verdict == ReviewVerdict::Rejected && !args.follow_ups.is_empty() {
        return Err(anyhow!(
            "--follow-up goes with an approval; reject with what the Rework has to resolve \
             in --note, and leave the rest to the next review. The verdict was not recorded"
        ));
    }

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
    // The brief says that the Reviewer may leave these out.
    let pending = store
        .current_review(before.id)?
        .filter(ItemReview::is_pending);
    let settled = pending.map(|review| review.dod).unwrap_or_default();
    let dod_verdicts = complete_verdicts(dod_verdicts, settled);
    if let Some(problem) = dod_coverage_problem(dod, verdict, &dod_verdicts) {
        if dod.enforce == Enforce::Block {
            return Err(anyhow!("{problem}; the verdict was not recorded"));
        }
        warnings.push(problem);
    }

    let auto_done = config.review_for(&board.slug).auto_done;
    let automatic = auto_review::awaits_verdict(&store, config, &board, &before)?;
    let outcome = store
        .finish_review(
            board.id,
            &args.key,
            verdict,
            args.note.as_deref(),
            &args.token,
            auto_done,
            EntryVerdicts {
                criteria: &criteria,
                dod: &dod_verdicts,
                follow_ups: &args.follow_ups,
            },
        )
        .context("record review verdict")?;

    let herdr = Herdr::new();
    let mode = ctx.config.workspace_mode_for(&board.slug);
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

    if args.json {
        println!("{}", serde_json::to_string_pretty(&outcome)?);
        print_notices(&progress.notices, None, true);
        return Ok(());
    }

    let key = &outcome.item.key;
    match verdict {
        // Another process may be faster, and there is no notice then.
        ReviewVerdict::Approved if auto_done => {
            println!("{key} review approved; it is accepted next, without a human")
        }
        ReviewVerdict::Approved => println!(
            "{key} review approved; item stays in Review (accept with `item move {key} done`)"
        ),
        ReviewVerdict::Rejected if automatic => {
            println!("{key} review rejected; Automatic Review takes it from here")
        }
        ReviewVerdict::Rejected => println!(
            "{key} review rejected; item stays in Review (a human can return it with `item rework`)"
        ),
    }
    if let Some(note) = &outcome.review.note {
        println!("note: {note}");
    }
    for entry in outcome.review.criteria.iter().chain(&outcome.review.dod) {
        let note = match (&entry.checked_commit, &entry.note) {
            (Some(commit), _) => format!(
                " — filled in: its check passed on commit {}",
                short_commit(commit)
            ),
            (None, Some(note)) => format!(" — {note}"),
            (None, None) => String::new(),
        };
        println!(
            "  {} {}{note}",
            if entry.met { "[x]" } else { "[!]" },
            hanging(&entry.text, 6),
        );
    }
    if !args.follow_ups.is_empty() {
        print_recorded(key, &outcome.follow_ups);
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
    if let Some(item) = store.get_item(board.id, &args.key)?
        && let Some(approved) = store.current_review(item.id)?
        && approved.state == ReviewState::Approved
    {
        let kept = auto_review::cancel_after_approval(&mut store, &item)?;
        if kept != TakeOver::Nothing {
            print_kept(&item.key, &kept, &approved, args.json)?;
            return Ok(());
        }
    }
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

/// Say that an approved item is left to the human after all, and how they go on.
fn print_kept(key: &str, kept: &TakeOver, approved: &ItemReview, json: bool) -> anyhow::Result<()> {
    if json {
        println!("{}", serde_json::to_string_pretty(approved)?);
        return Ok(());
    }
    match kept {
        TakeOver::Rework => println!(
            "{key} is not returned for Rework automatically any more; it stays in Review \
             (return it with `item rework {key}`)"
        ),
        _ => println!(
            "{key} is not accepted automatically any more; it stays in Review \
             (accept with `item move {key} done`)"
        ),
    }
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
