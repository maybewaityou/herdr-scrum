//! `item start`: agents on this computer and, for items of other Machines, over there.

use std::collections::HashMap;

use anyhow::{anyhow, bail};
use serde::Serialize;

use super::context::{Ctx, open_board};
use super::item::{print_start, warn_left_open};
use super::refusal::{waiting_command, with_advice, with_start_advice};
use crate::cli::ItemStartArgs;
use crate::domain::short_commit;
use crate::service::{
    DispatchOptions, DispatchOutcome, ExceededLimit, StartOptions, StartOutcome, StartUpdate,
    dispatch_planned, exceeded_by_work, plan_starts, start_items,
};

/// One item in the output of `item start --json`.
#[derive(Serialize)]
#[serde(untagged)]
enum Started {
    Here(Box<StartOutcome>),
    Elsewhere(Box<DispatchOutcome>),
}

pub fn start(args: ItemStartArgs, ctx: Ctx<'_>) -> anyhow::Result<()> {
    let (mut store, board) = open_board(ctx, args.dry_run)?;
    let on = args.on.as_deref();
    let plan = match plan_starts(&store, &board, ctx.config, &args.keys, on, args.force) {
        Ok(plan) => plan,
        Err(error) => {
            return Err(with_start_advice(error));
        }
    };
    let mut elsewhere = plan
        .places()
        .filter_map(|(key, machine)| Some((key, machine?)));
    if let Some((key, machine)) = elsewhere.next() {
        guard_agent_args(&args.agent_args, key, Some(machine))?;
    }
    let mut options = StartOptions::from_config(ctx.config, &board, args.agent.clone())?;
    options.dry_run = args.dry_run;
    options.force = args.force;
    if !args.agent_args.is_empty() {
        options.agent_args = args.agent_args.into();
    }

    // First, because nothing is started if a Machine is Offline, and it only takes seconds.
    let elsewhere = DispatchOptions {
        agent: args.agent,
        force: args.force,
        dry_run: args.dry_run,
    };
    let dispatched =
        dispatch_planned(&mut store, &board, ctx.config, &plan, &elsewhere).map_err(with_advice)?;
    let results = dispatched.results.into_iter();
    let mut results: HashMap<String, anyhow::Result<Started>> = results
        .map(|(key, result)| {
            (
                key,
                result.map(|outcome| Started::Elsewhere(Box::new(outcome))),
            )
        })
        .collect();

    let here = plan.here();
    if args.on.is_some() && !here.is_empty() && !args.dry_run {
        let keys: Vec<String> = here.iter().map(|item| item.key.clone()).collect();
        store.assign_items(board.id, &keys, args.on.as_deref())?;
    }
    start_items(&board, &here, &options, |key, update| match update {
        // A setup can take minutes. stdout is for the result.
        StartUpdate::Preparing(step) => eprintln!("{key}: {step}"),
        StartUpdate::Finished(result) => {
            results.insert(key.to_string(), result.map(Started::Here));
        }
    });
    let mut started = Vec::new();
    let mut failed = Vec::new();
    for (key, _) in plan.places() {
        match results.remove(key) {
            Some(Ok(outcome)) => started.push(outcome),
            Some(Err(error)) => {
                failed.push((key, with_advice(waiting_command(error, key))));
            }
            None => {}
        }
    }

    for outcome in &started {
        if let Started::Here(outcome) = outcome {
            warn_left_open(&outcome.left_open);
        }
    }
    for warning in &dispatched.warnings {
        eprintln!("warning: {warning}");
    }
    if !args.dry_run {
        let keys: Vec<&str> = started
            .iter()
            .map(|outcome| match outcome {
                Started::Here(outcome) => outcome.key.as_str(),
                Started::Elsewhere(outcome) => outcome.key.as_str(),
            })
            .collect();
        let items: Vec<_> = keys
            .into_iter()
            .filter_map(|key| store.get_item(board.id, key).ok().flatten())
            .collect();
        let warnings = exceeded_by_work(&store, &board, ctx.config, &items);
        for warning in warnings
            .unwrap_or_default()
            .iter()
            .map(ExceededLimit::warning)
        {
            eprintln!("warning: {warning}");
        }
    }

    // One key keeps the error and the JSON of a single start.
    let single = args.keys.len() == 1;
    if single && let Some((_, error)) = failed.pop() {
        return Err(error);
    }
    if args.json {
        let json = if single {
            serde_json::to_string_pretty(&started[0])?
        } else {
            serde_json::to_string_pretty(&started)?
        };
        println!("{json}");
    } else {
        for (index, outcome) in started.iter().enumerate() {
            if index > 0 {
                println!();
            }
            match outcome {
                Started::Here(outcome) => print_start(outcome, None),
                Started::Elsewhere(outcome) => print_dispatch(outcome, false),
            }
        }
    }
    for (key, error) in &failed {
        eprintln!("{key}: {error:#}");
    }
    if failed.is_empty() {
        Ok(())
    } else {
        Err(anyhow!(
            "{} of {} items did not start",
            failed.len(),
            plan.places().count()
        ))
    }
}

/// The arguments of an agent are up to the computer that it runs on.
pub(super) fn guard_agent_args(
    agent_args: &[String],
    key: &str,
    machine: Option<&str>,
) -> anyhow::Result<()> {
    if agent_args.is_empty() {
        return Ok(());
    }
    let Some(machine) = machine else {
        bail!(
            "--agent-arg is only for agents on this computer, and the queue may choose another \
             machine for {key}; `--on NAME` with the name of this computer starts it here"
        );
    };
    bail!(
        "--agent-arg is only for agents on this computer, and {key} is started on {machine}; \
         the arguments there are up to `[agent_args]` and `[extra_agent_args]` in its own \
         config.toml"
    )
}

/// `is_chosen` says whether it was the queue that chose the Machine.
pub(super) fn print_dispatch(outcome: &DispatchOutcome, is_chosen: bool) {
    let (key, machine) = (&outcome.key, &outcome.machine);
    let by_queue = if is_chosen {
        ", chosen by the queue"
    } else {
        ""
    };
    if outcome.dry_run {
        println!("dry run for {key} (no changes)");
        println!("machine: {machine}{by_queue}");
    } else {
        println!(
            "dispatched {key} to {machine}{by_queue}; it stays Ready until its agent has started \
             there"
        );
    }
    println!("agent:     {}", outcome.agent);
    if let Some(earlier_work) = &outcome.earlier_work {
        println!("earlier:   {earlier_work}");
    }
    if let Some(warning) = &outcome.warning {
        println!("warning:   {warning}");
    }
    println!("branch:    {}", outcome.branch);
    let commit = short_commit(&outcome.base_commit);
    println!("base:      {} at {commit}", outcome.base_branch);
    if let Some(setup) = &outcome.setup {
        println!("setup:     {setup}");
    }
}
