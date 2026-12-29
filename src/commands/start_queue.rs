//! `item start --queue`, `item unqueue`, and what else moves the Start Queue on.

use std::collections::HashMap;

use anyhow::{Context, anyhow};
use serde::Serialize;

use super::context::{Ctx, open_board, resolve_board, resolve_own_board};
use super::item::{print_start, warn_left_open};
use super::refusal::with_advice;
use super::sync::print_notices;
use crate::cli::{ItemStartArgs, ItemStartQueuedArgs, ItemUnqueueArgs};
use crate::config::Config;
use crate::domain::{Board, Item, QueuedStart};
use crate::output;
use crate::service::auto_review::Progress;
use crate::service::{
    QueuedAgent, StartOptions, StartOutcome, StartUpdate, cancel_start, preview_starts, queue,
    queue_starts, start_claimed, start_items, start_queue,
};
use crate::store::Store;

/// One item in the output of `item start --queue --json`.
#[derive(Serialize)]
#[serde(untagged)]
enum Queued<'a> {
    Started(Box<StartOutcome>),
    Waits {
        key: &'a str,
        queued_start: &'a QueuedStart,
    },
}

/// Start the items that can start now, and have the others start by themselves.
pub fn queue(args: ItemStartArgs, ctx: Ctx<'_>) -> anyhow::Result<()> {
    let config = ctx.config;
    let (mut store, board) = open_board(ctx, args.dry_run)?;
    let mut agent = QueuedAgent::from_config(config, args.agent);
    agent.args = (!args.agent_args.is_empty()).then_some(args.agent_args);

    let queue = if args.dry_run {
        preview_starts
    } else {
        queue_starts
    };
    let queued = queue(&mut store, &board, config, &args.keys, &agent)?;
    let mut results = HashMap::new();
    let mut report = |key: &str, update: StartUpdate| match update {
        // As with a plain start, stdout is for the result.
        StartUpdate::Preparing(step) => eprintln!("{key}: {step}"),
        StartUpdate::Finished(result) => {
            results.insert(key.to_string(), result);
        }
    };
    if args.dry_run {
        let mut options = StartOptions::from_config(config, &board, Some(agent.kind))?;
        options.dry_run = true;
        options.agent_args = agent.args.unwrap_or(options.agent_args);
        let starting = queued.iter().filter(|(_, queued)| queued.is_starting());
        let items: Vec<Item> = starting.map(|(item, _)| item.clone()).collect();
        start_items(&board, &items, &options, &mut report);
    } else {
        start_claimed(&board, config, &queued, &mut report);
    }

    let mut lines = Vec::new();
    let mut failed = Vec::new();
    for (item, queued) in &queued {
        match results.remove(&item.key) {
            Some(Ok(outcome)) => {
                warn_left_open(&outcome.left_open);
                lines.push(Queued::Started(outcome));
            }
            Some(Err(error)) => failed.push((&item.key, with_advice(error))),
            None => lines.push(Queued::Waits {
                key: &item.key,
                queued_start: queued,
            }),
        }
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
        if let Queued::Started(outcome) = line {
            if !is_first {
                println!();
            }
            is_first = false;
            print_start(outcome);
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
            Ok((queued, progress)) => {
                print_progress(&progress, args.json);
                left.push(serde_json::json!({ "key": key, "was_starting": queued.is_starting() }));
                if !args.json {
                    println!("{key} is out of the start queue; it stays Ready");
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
