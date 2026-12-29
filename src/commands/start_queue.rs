//! `item start --queue`, `item unqueue`, and what else moves the Start Queue on.

use std::collections::HashMap;

use anyhow::{Context, anyhow};
use serde::Serialize;

use super::context::{Ctx, open_board, resolve_board, resolve_own_board};
use super::item::{print_start, warn_left_open};
use super::refusal::with_advice;
use super::start::{guard_agent_args, print_dispatch};
use super::sync::print_notices;
use crate::cli::{ItemStartArgs, ItemStartQueuedArgs, ItemUnqueueArgs};
use crate::config::Config;
use crate::domain::{Board, Item, QueuedStart};
use crate::output;
use crate::service::auto_review::Progress;
use crate::service::{
    DispatchOutcome, QueuedAgent, StartOptions, StartOutcome, StartUpdate, cancel_start,
    dispatch_queued, look_around, preview_dispatches, preview_starts, queue, queue_starts,
    queue_starts_on, split_by_place, start_claimed, start_items, start_queue,
};
use crate::store::Store;

/// One item in the output of `item start --queue --json`.
#[derive(Serialize)]
#[serde(untagged)]
enum Queued<'a> {
    Started(Box<StartOutcome>),
    Dispatched(Box<DispatchOutcome>),
    Waits {
        key: &'a str,
        queued_start: Box<QueuedStart>,
    },
}

/// Start the items that can start now, and have the others start by themselves.
pub fn queue(args: ItemStartArgs, ctx: Ctx<'_>) -> anyhow::Result<()> {
    let config = ctx.config;
    let (mut store, board) = open_board(ctx, args.dry_run)?;
    let on = args.on.as_deref();
    let (_, elsewhere) = split_by_place(&store, &board, &args.keys, on)?;
    if let Some(key) = elsewhere.first() {
        let item = store.get_item(board.id, key)?;
        let machine = item.and_then(|item| item.machine).unwrap_or_default();
        guard_agent_args(&args.agent_args, key, on.unwrap_or(&machine))?;
        if !args.dry_run {
            look_around(&mut store, &board);
        }
    }
    let mut agent = QueuedAgent::from_config(config, args.agent);
    agent.args = (!args.agent_args.is_empty()).then_some(args.agent_args);

    let keys = &args.keys;
    let queued = match on {
        _ if args.dry_run => preview_starts(&mut store, &board, config, keys, on, &agent),
        Some(on) => queue_starts_on(&mut store, &board, config, keys, on, &agent),
        None => queue_starts(&mut store, &board, config, keys, &agent),
    };
    let queued = queued.map_err(with_advice)?;

    let mut results: HashMap<String, anyhow::Result<Queued<'_>>> = HashMap::new();
    let mut warnings = Vec::new();
    if queued
        .iter()
        .any(|(_, queued)| queued.destination.is_some())
    {
        // First, because it only takes seconds, and preparing a worktree can take minutes.
        let dispatched = if args.dry_run {
            preview_dispatches(&mut store, &board, config, &queued)
        } else {
            let dispatched = dispatch_queued(&mut store, &board, config, &queued)?;
            warnings = dispatched.warnings;
            dispatched.results
        };
        for (key, result) in dispatched {
            let result = result.map(|outcome| Queued::Dispatched(Box::new(outcome)));
            results.insert(key, result);
        }
    }
    let mut report = |key: &str, update: StartUpdate| match update {
        // As with a plain start, stdout is for the result.
        StartUpdate::Preparing(step) => eprintln!("{key}: {step}"),
        StartUpdate::Finished(result) => {
            results.insert(key.to_string(), result.map(Queued::Started));
        }
    };
    if args.dry_run {
        let mut options = StartOptions::from_config(config, &board, Some(agent.kind))?;
        options.dry_run = true;
        options.agent_args = agent.args.unwrap_or(options.agent_args);
        let is_starting_here =
            |queued: &QueuedStart| queued.is_starting() && queued.machine().is_none();
        let starting = queued.iter().filter(|(_, queued)| is_starting_here(queued));
        let items: Vec<Item> = starting.map(|(item, _)| item.clone()).collect();
        start_items(&board, &items, &options, &mut report);
    } else {
        start_claimed(&board, config, &queued, &mut report);
    }

    let mut lines = Vec::new();
    let mut failed = Vec::new();
    for (item, queued) in &queued {
        match results.remove(&item.key) {
            Some(Ok(line)) => {
                if let Queued::Started(outcome) = &line {
                    warn_left_open(&outcome.left_open);
                }
                lines.push(line);
            }
            Some(Err(error)) => failed.push((&item.key, with_advice(error))),
            None => lines.push(Queued::Waits {
                key: &item.key,
                queued_start: match queued.destination {
                    // Others were dispatched since, and are not ahead of it any more.
                    Some(_) if !args.dry_run => store.queued_start_by_id(queued.id)?,
                    _ => None,
                }
                .unwrap_or_else(|| queued.clone())
                .into(),
            }),
        }
    }
    for warning in &warnings {
        eprintln!("warning: {warning}");
    }
    if args.json {
        // One key keeps the JSON of a single start.
        if let ([line], 1) = (&lines[..], args.keys.len()) {
            println!("{}", serde_json::to_string_pretty(line)?);
        } else {
            println!("{}", serde_json::to_string_pretty(&lines)?);
        }
    } else {
        print_lines(&lines);
    }
    if !args.dry_run {
        go_on(&mut store, &board, config, args.json);
    }

    if queued.len() == 1
        && let Some((_, error)) = failed.pop()
    {
        return Err(error);
    }
    for (key, error) in &failed {
        eprintln!("{key}: {error:#}");
    }
    if failed.is_empty() {
        return Ok(());
    }
    Err(anyhow!(
        "{} of {} items did not start",
        failed.len(),
        queued.len()
    ))
}

fn print_lines(lines: &[Queued<'_>]) {
    let mut is_first = true;
    for line in lines {
        if matches!(line, Queued::Waits { .. }) {
            continue;
        }
        if !is_first {
            println!();
        }
        is_first = false;
        match line {
            Queued::Started(outcome) => print_start(outcome),
            Queued::Dispatched(outcome) => print_dispatch(outcome),
            Queued::Waits { .. } => {}
        }
    }
    let mut waits = false;
    for line in lines {
        if let Queued::Waits { key, queued_start } = line {
            if !is_first && !waits {
                println!();
            }
            waits = true;
            println!("{key}: {}", queued_start.standing());
        }
    }
    if waits {
        println!("each starts by itself; `item unqueue KEY` takes it out of the queue");
    }
}

pub fn unqueue(args: ItemUnqueueArgs, ctx: Ctx<'_>) -> anyhow::Result<()> {
    let mut store = Store::open_default().context("open scrum database")?;
    let board = resolve_board(&mut store, ctx)?.board;
    let mut left = Vec::new();
    let mut failed = Vec::new();
    for key in &args.keys {
        match cancel_start(&mut store, &board, ctx.config, key) {
            Ok((cancelled, progress)) => {
                print_progress(&progress, args.json);
                let was_starting = cancelled.was_starting;
                left.push(serde_json::json!({ "key": key, "was_starting": was_starting }));
                if args.json {
                    continue;
                }
                match cancelled.machine {
                    Some(machine) => println!(
                        "{key} is out of the start queue; it stays Ready and assigned to {machine}"
                    ),
                    None => println!("{key} is out of the start queue; it stays Ready"),
                }
            }
            Err(error) => failed.push(error),
        }
    }
    if args.json {
        println!("{}", serde_json::to_string_pretty(&left)?);
    }
    if args.keys.len() == 1
        && let Some(error) = failed.pop()
    {
        return Err(error);
    }
    for error in &failed {
        eprintln!("{error:#}");
    }
    if failed.is_empty() {
        return Ok(());
    }
    let (failed, all) = (failed.len(), args.keys.len());
    Err(anyhow!("{failed} of {all} items were not in the queue"))
}

/// What the tab of an item in the Start Queue runs once it is its turn.
pub fn start_queued(args: ItemStartQueuedArgs, ctx: Ctx<'_>) -> anyhow::Result<()> {
    let mut store = Store::open_default().context("open scrum database")?;
    // An item that was dispatched to this computer is there as well.
    let board = resolve_own_board(&mut store, ctx)?;
    let out = &mut output::stdout();
    start_queue::run_turn(&mut store, &board, ctx.config, &args.key, args.id, out)
}

/// What follows from a change that items in a queue may have waited for.
pub fn go_on(store: &mut Store, board: &Board, config: &Config, json: bool) {
    print_progress(&queue::go_on(store, board, config), json);
}

pub fn print_progress(progress: &Progress, json: bool) {
    print_notices(&progress.notices, None, json);
    for warning in &progress.warnings {
        eprintln!("warning: {warning}");
    }
}
