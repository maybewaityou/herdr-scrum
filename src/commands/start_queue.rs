//! `item start --queue`, `item unqueue`, and what else moves the Start Queue on.

use std::collections::HashMap;

use anyhow::{Context, anyhow};
use serde::Serialize;

use super::context::{Ctx, open_board, resolve_board, resolve_own_board};
use super::item::{print_start, warn_left_open};
use super::refusal::{waiting_command, with_advice};
use super::start::{guard_agent_args, print_dispatch};
use super::sync::print_notices;
use crate::cli::{ItemStartArgs, ItemStartQueuedArgs, ItemUnqueueArgs};
use crate::config::Config;
use crate::domain::{Board, Item, Message, QueueChoice, QueuedStart};
use crate::output;
use crate::service::auto_review::Progress;
use crate::service::{
    DispatchOutcome, QueueFor, QueuedAgent, StartOptions, StartOutcome, StartUpdate, cancel_start,
    chosen_queue, dispatch_queued, first_elsewhere, look_around, preview_dispatches,
    preview_starts, queue, queue_starts, start_claimed, start_items, start_queue,
};
use crate::store::Store;

/// One item in the output of `item start --queue --json`.
#[derive(Serialize)]
#[serde(untagged)]
enum Queued<'a> {
    Started(Chosen<StartOutcome>),
    Dispatched(Chosen<DispatchOutcome>),
    Waits {
        key: &'a str,
        queued_start: Box<QueuedStart>,
    },
}

/// What has become of an item, and that the queue chose the Machine for it, if it did.
#[derive(Serialize)]
struct Chosen<T> {
    #[serde(flatten)]
    outcome: Box<T>,
    #[serde(skip_serializing_if = "Option::is_none")]
    machine_choice: Option<QueueChoice>,
}

impl<T> Chosen<T> {
    /// The choice comes later, from the entry of the queue.
    fn new(outcome: T) -> Self {
        Self {
            outcome: Box::new(outcome),
            machine_choice: None,
        }
    }
}

/// Start the items that can start now, and have the others start by themselves.
pub fn queue(args: ItemStartArgs, ctx: Ctx<'_>) -> anyhow::Result<()> {
    let config = ctx.config;
    let (mut store, board) = open_board(ctx, args.dry_run)?;
    let queue_for = match args.on.as_deref() {
        Some(name) => QueueFor::Machine(name),
        None if args.anywhere => QueueFor::Any,
        None => QueueFor::Usual,
    };
    let keys = &args.keys;
    if let Some((key, machine)) = first_elsewhere(&store, &board, config, keys, queue_for)? {
        guard_agent_args(&args.agent_args, &key, machine.as_deref())?;
        if !args.dry_run {
            look_around(&mut store, &board);
        }
    }
    let mut agent = QueuedAgent::from_config(config, args.agent);
    agent.args = (!args.agent_args.is_empty()).then_some(args.agent_args);

    let queued = if args.dry_run {
        preview_starts(&mut store, &board, config, keys, queue_for, &agent)
    } else {
        queue_starts(&mut store, &board, config, keys, queue_for, &agent)
    };
    let queued = queued.map_err(with_advice)?;

    let mut results: HashMap<String, anyhow::Result<Queued<'_>>> = HashMap::new();
    let mut warnings = Vec::new();
    if queued
        .iter()
        .any(|(_, queued)| queued.may_start_elsewhere())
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
            let result = result.map(|outcome| Queued::Dispatched(Chosen::new(outcome)));
            results.insert(key, result);
        }
    }
    let mut report = |key: &str, update: StartUpdate| match update {
        // As with a plain start, stdout is for the result.
        StartUpdate::Preparing(step) => eprintln!("{key}: {step}"),
        StartUpdate::Finished(result) => {
            let result = result.map(|outcome| Queued::Started(Chosen::new(*outcome)));
            results.insert(key.to_string(), result);
        }
    };
    if args.dry_run {
        let mut options = StartOptions::from_config(config, &board, Some(agent.kind))?;
        options.dry_run = true;
        if let Some(args) = agent.args {
            options.agent_args = args.into();
        }
        let is_starting_here =
            |queued: &QueuedStart| queued.is_starting() && queued.machine().is_none();
        let starting = queued.iter().filter(|(_, queued)| is_starting_here(queued));
        let items: Vec<Item> = starting.map(|(item, _)| item.clone()).collect();
        start_items(&board, &items, &options, &mut report);
    } else {
        start_claimed(&board, config, &queued, &mut report);
    }

    // Others were dispatched since, and are not ahead of those that wait any more.
    let mut queue: HashMap<i64, QueuedStart> = HashMap::new();
    if !args.dry_run {
        let now = chosen_queue(&store, &board, config)?.into_iter();
        queue.extend(now.map(|(_, queued)| (queued.id, queued)));
    }
    let mut lines = Vec::new();
    let mut failed = Vec::new();
    for (item, queued) in &queued {
        match results.remove(&item.key) {
            Some(Ok(mut line)) => {
                // It may be another one than when the item was queued.
                let chosen = |machine| {
                    queued.choice.as_ref().map(|_| QueueChoice {
                        now: machine,
                        ..QueueChoice::default()
                    })
                };
                match &mut line {
                    Queued::Started(started) => {
                        warn_left_open(&started.outcome.left_open);
                        started.machine_choice = queued.choice.clone();
                    }
                    Queued::Dispatched(dispatched) => {
                        let machine = dispatched.outcome.machine.clone();
                        dispatched.machine_choice = chosen(Some(machine));
                    }
                    Queued::Waits { .. } => {}
                }
                lines.push(line);
            }
            Some(Err(error)) => {
                failed.push((&item.key, with_advice(waiting_command(error, &item.key))));
            }
            None => lines.push(Queued::Waits {
                key: &item.key,
                queued_start: match queue.remove(&queued.id) {
                    Some(now) if queued.may_start_elsewhere() => now.into(),
                    _ => queued.clone().into(),
                },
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
            Queued::Started(started) => {
                let choice = started.machine_choice.as_ref();
                let here = choice.and_then(|choice| choice.now.clone());
                let chosen = here.map(|here| Message::new("{}, chosen by the queue", [here]));
                print_start(&started.outcome, chosen.as_ref());
            }
            Queued::Dispatched(dispatched) => {
                print_dispatch(&dispatched.outcome, dispatched.machine_choice.is_some());
            }
            Queued::Waits { .. } => {}
        }
    }
    let mut waits = false;
    let mut unmerged = Vec::new();
    for line in lines {
        if let Queued::Waits { key, queued_start } = line {
            if !is_first && !waits {
                println!();
            }
            waits = true;
            let chosen = queued_start.chosen_as_well();
            let chosen = chosen.map(|chosen| format!(" · {chosen}"));
            let standing = queued_start.standing();
            println!("{key}: {standing}{}", chosen.unwrap_or_default());
            if !queued_start.waits_for_merge.is_empty() {
                unmerged.push((key, queued_start));
            }
        }
    }
    // One line is enough, however many there are.
    let way_out = match unmerged[..] {
        [] => None,
        [(key, queued)] => queued.if_merged_unseen(key),
        [(_, queued), ..] => queued.if_merged_unseen("KEY"),
    };
    if let Some(way_out) = way_out {
        println!("{way_out}");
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
