//! `item`: creating, listing, showing, editing, moving and linking items, and every other
//! subcommand of it that has no module of its own.

use std::borrow::Cow;
use std::collections::HashMap;
use std::slice;

use anyhow::{Context, anyhow};
use jiff::{Timestamp, ZonedDateTime};
use serde::Serialize;

use crate::cli::{
    ItemArchiveArgs, ItemArgs, ItemBlockArgs, ItemCheckArgs, ItemCommand, ItemDependArgs,
    ItemEditArgs, ItemEndLeftoversArgs, ItemEstimateArgs, ItemFocusArgs, ItemLinkArgs,
    ItemListArgs, ItemMoveArgs, ItemNewArgs, ItemPromptArgs, ItemRankArgs, ItemRefineArgs,
    ItemReworkArgs, ItemShowArgs, ItemStepsArgs, ItemTakeBackArgs, ItemTakeInArgs,
    ItemTransferArgs, ItemUnblockArgs, ItemUnlinkArgs, SprintArg,
};
use crate::commands::context::{
    Ctx, Place, as_of, board_named, guard_own, look_up_board, look_up_board_of,
    look_up_focus_board, resolve_board, resolve_board_of, resolve_own_board,
};
use crate::commands::follow_up::{print_follow_up, print_recorded};
use crate::commands::hub::presence_text;
use crate::commands::refusal::{waiting_command, waiting_commands_in, with_advice};
use crate::commands::sync::print_notices;
use crate::commands::{start, start_queue};
use crate::config::Config;
use crate::domain::dispatch::Dispatch;
use crate::domain::facilitator::format_lasted;
use crate::domain::{
    Acceptance, AcceptancePart, AgentWait, Board, Completion, CurrentRework, Difficulty,
    ExtraChanges, Item, ItemEdit, ItemEvent, ItemFinalize, ItemKind, Message, NewItem, Presence,
    QueuedStart, ReviewState, ReworkBy, ReworkKind, ShownItem, Status, Steps, automatic_acceptance,
    hanging, reworks_since_acceptance, short_commit,
};
use crate::herdr::{Herdr, PluginContext, own_pane_id};
use crate::output;
use crate::service::auto_review::{self, CheckRequest, CheckRun, check_item};
use crate::service::check_queue;
use crate::service::dod::dod_status;
use crate::service::focus::FocusError;
use crate::service::focus_elsewhere::{self, SeenOn};
use crate::service::leftovers;
use crate::service::moves::readiness_problems;
use crate::service::refine;
use crate::service::saved_progress;
use crate::service::take_back::{self, TakeBack};
use crate::service::worktree::mode_of_the_work_in;
use crate::service::{
    ArchiveAction, ArchiveResult, CopyHere, EditedItem, LeftOpen, MoveOptions, PassedOn, Prompted,
    StartOptions, StartOutcome, TakenIn, Undelivered, announce, archive_items, arrived_reports,
    block_item, chosen_queue, copy_item, edit_item_interactive, focus_item, guard_new_item,
    link_item, move_many, move_one, planner_cwd, ready_to_start, refresh_item_badges,
    refresh_workspace_summary, release_items, report_completion, report_steps, review_progress,
    rework_item, send_prompt, take_in_arrived, take_in_by_hand, too_hard_by_now, unblock_item,
    update_item,
};
use crate::store::{ItemFilter, NewReport, NewRework, ReorderTarget, Store};

pub fn run(args: ItemArgs, ctx: Ctx<'_>) -> anyhow::Result<()> {
    let result = match args.command {
        ItemCommand::New(args) => new_item(args, ctx),
        ItemCommand::List(args) => list_items(args, ctx),
        ItemCommand::Show(args) => show_item(args, ctx),
        ItemCommand::Move(args) => move_item(args, ctx),
        ItemCommand::Start(args) if args.queue => start_queue::queue(args, ctx),
        ItemCommand::Start(args) => start::start(args, ctx),
        ItemCommand::Unqueue(args) => start_queue::unqueue(args, ctx),
        ItemCommand::StartQueued(args) => start_queue::start_queued(args, ctx),
        ItemCommand::EndLeftovers(args) => end_leftovers(args, ctx),
        ItemCommand::TakeIn(args) => take_in(args, ctx),
        ItemCommand::Review(args) => crate::commands::review::run(args, ctx),
        ItemCommand::Check(args) => check(args, ctx),
        ItemCommand::Test(args) => crate::commands::agent_test::run_for_item(args, ctx),
        ItemCommand::Finalize(args) => crate::commands::finalize::run(args, ctx),
        ItemCommand::Rework(args) => rework(args, ctx),
        ItemCommand::Prompt(args) => prompt(args, ctx),
        ItemCommand::Focus(args) => focus(args, ctx),
        ItemCommand::Link(args) => link(args, ctx),
        ItemCommand::Unlink(args) => unlink(args, ctx),
        ItemCommand::TakeBack(args) => take_back(args, ctx),
        ItemCommand::Edit(args) => edit(args, ctx),
        ItemCommand::Block(args) => block(args, ctx),
        ItemCommand::Unblock(args) => unblock(args, ctx),
        ItemCommand::Steps(args) => steps(args, ctx),
        ItemCommand::Depend(args) => depend(args, ctx, true),
        ItemCommand::Undepend(args) => depend(args, ctx, false),
        ItemCommand::Archive(args) => archive(args, ctx, true),
        ItemCommand::Unarchive(args) => archive(args, ctx, false),
        ItemCommand::Rank(args) => rank(args, ctx),
        ItemCommand::Transfer(args) => transfer(args, ctx),
        ItemCommand::Refine(args) => refine_item(args, ctx),
        ItemCommand::Estimate(args) => estimate_item(args, ctx),
    };
    result.map_err(with_advice)
}

fn refine_item(args: ItemRefineArgs, ctx: Ctx<'_>) -> anyhow::Result<()> {
    let mut store = Store::open_default().context("open scrum database")?;
    let board = resolve_board(&mut store, ctx)?.board;
    let item = store
        .get_item(board.id, &args.key)?
        .ok_or_else(|| anyhow!("item not found: {}", args.key))?;
    let config = ctx.config;

    let refinement = match args.from.as_deref() {
        Some(path) => refine::parse_refinement(&read_text_file(path)?)?,
        None => {
            let product_goal = store.active_product_goal(board.id)?.map(|goal| goal.text);
            let system = refine::refine_system_prompt(
                &board,
                &item,
                config.dor_for(&board.slug),
                product_goal.as_deref(),
            );
            if !args.json {
                eprintln!("asking the planner to refine {}…", item.key);
            }
            refine::request_refinement(&config.sprint_planner, &system, &planner_cwd(&board))?
        }
    };

    let apply =
        args.apply || (!args.json && confirm("apply this refinement? [y/N] ", &refinement, &item)?);
    if !apply {
        if args.json {
            println!(
                "{}",
                serde_json::to_string_pretty(&serde_json::json!({
                    "key": item.key,
                    "applied": false,
                    "refinement": refinement,
                }))?
            );
        } else {
            println!(
                "not applied; save the JSON (`--json`) and re-run with `--from FILE --apply` to write it"
            );
        }
        return Ok(());
    }

    let (updated, children) =
        refine::apply_refinement(&mut store, &item, &refinement, own_pane_id().as_deref())?;
    if let Some(warning) = too_hard_by_now(&store, config, &item, &updated)? {
        eprintln!("warning: {warning}");
    }
    refresh_item_badges(
        &Herdr::new(),
        &store,
        &updated,
        mode_of_the_work_in(&store, &board, ctx.config, &updated),
    );
    if args.json {
        println!(
            "{}",
            serde_json::to_string_pretty(&serde_json::json!({
                "key": updated.key,
                "applied": true,
                "refinement": refinement,
                "item": ShownItem(&updated),
                "children": children,
            }))?
        );
    } else {
        print_item(&updated);
        for child in &children {
            println!("  split → {} {}", child.key, child.title);
        }
        let problems = readiness_problems(&store, &board, config, &updated)?;
        if !problems.is_empty() {
            println!("  still not ready: {}", Message::join(&problems, ", "));
        }
    }
    Ok(())
}

/// Show the proposal and ask on a terminal; never prompts without one.
fn confirm(question: &str, refinement: &refine::Refinement, item: &Item) -> anyhow::Result<bool> {
    println!("refinement for {} {}", item.key, item.title);
    if let Some(points) = refinement.points {
        println!("  points:      {} → {points}", item.points_label());
    }
    if let Some(difficulty) = refinement.difficulty {
        let before = item.difficulty.map_or("-", Difficulty::as_str);
        println!("  difficulty:  {before} → {difficulty}");
    }
    if let Some(acceptance) = &refinement.acceptance {
        println!("  acceptance:\n{}", indent(acceptance));
    }
    if let Some(description) = &refinement.description {
        println!("  description (only if missing):\n{}", indent(description));
    }
    for child in &refinement.split {
        let points = child.points.map(|points| format!("{points}pt"));
        let difficulty = child.difficulty.map(|difficulty| difficulty.to_string());
        let size: Vec<String> = points.into_iter().chain(difficulty).collect();
        let size = match size.is_empty() {
            true => String::new(),
            false => format!(" ({})", size.join(", ")),
        };
        println!("  split:       {}{size}", child.title);
    }
    if let Some(notes) = &refinement.notes {
        println!("  notes:       {notes}");
    }
    use std::io::{BufRead, IsTerminal, Write};
    // The question is on stderr, where the human sees it even if stdout goes to `head` or `tee`.
    if !std::io::stdin().is_terminal() || !output::stderr().is_terminal() {
        return Ok(false);
    }
    eprint!("{question}");
    output::stderr().flush()?;
    let mut answer = String::new();
    std::io::stdin().lock().read_line(&mut answer)?;
    Ok(matches!(answer.trim(), "y" | "Y" | "yes"))
}

/// A stored RFC 3339 time in the reader's local time zone, as the details show it.
fn local_time(value: &str) -> String {
    value
        .parse::<Timestamp>()
        .map(|at| {
            at.to_zoned_datetime(jiff::tz::TimeZone::system())
                .strftime("%Y-%m-%d %H:%M")
                .to_string()
        })
        .unwrap_or_else(|_| value.to_string())
}

fn indent(text: &str) -> String {
    text.lines()
        .map(|line| format!("    {line}"))
        .collect::<Vec<_>>()
        .join("\n")
}

fn estimate_item(args: ItemEstimateArgs, ctx: Ctx<'_>) -> anyhow::Result<()> {
    let (store, board) = look_up_board(ctx)?;
    let item = store
        .get_item(board.id, &args.key)?
        .ok_or_else(|| anyhow!("item not found: {}", args.key))?;
    let config = ctx.config;
    let system = refine::estimate_system_prompt(&board, &item);
    if !args.json {
        eprintln!(
            "asking {} independent estimator(s) about {}…",
            args.runs, item.key
        );
    }
    let estimates = refine::run_estimates(
        &config.sprint_planner,
        &system,
        &planner_cwd(&board),
        usize::from(args.runs),
    );
    let spread = refine::spread(&estimates);

    if args.json {
        println!(
            "{}",
            serde_json::to_string_pretty(&serde_json::json!({
                "key": item.key,
                "current_points": item.points,
                "estimates": estimates,
                "spread": spread,
            }))?
        );
        return Ok(());
    }
    for estimate in &estimates {
        match (estimate.points, &estimate.error) {
            (Some(points), _) => println!(
                "  #{} {points:>3}pt  {}",
                estimate.run,
                estimate.rationale.as_deref().unwrap_or("")
            ),
            (None, Some(error)) => println!("  #{} failed: {error}", estimate.run),
            (None, None) => println!("  #{} no estimate", estimate.run),
        }
    }
    match spread {
        Some(spread) => {
            println!(
                "range {}–{} · median {}{}",
                spread.min,
                spread.max,
                spread.median,
                if spread.diverges {
                    " · estimates diverge: discuss the differences before deciding"
                } else {
                    ""
                }
            );
            println!(
                "you decide: `herdr-scrum item edit {} --points N`",
                item.key
            );
        }
        None => println!("no estimator produced a number"),
    }
    Ok(())
}

fn new_item(args: ItemNewArgs, ctx: Ctx<'_>) -> anyhow::Result<()> {
    let mut store = Store::open_default().context("open scrum database")?;
    let board = resolve_board(&mut store, ctx)?.board;

    let context = args.from_context.then(PluginContext::from_env).flatten();
    let workspace_id = context
        .as_ref()
        .and_then(|context| context.workspace_id.clone());
    let pane_id = context
        .as_ref()
        .and_then(|context| context.focused_pane_id.clone());
    let agent_name = context
        .as_ref()
        .and_then(|context| context.focused_pane_agent.clone());

    let sprint_id = match args.sprint {
        SprintArg::Auto => store.current_sprint(board.id)?.map(|sprint| sprint.id),
        SprintArg::Current => Some(
            store
                .current_sprint(board.id)?
                .map(|sprint| sprint.id)
                .ok_or_else(|| anyhow!("no active sprint; run `herdr-scrum sprint start` first"))?,
        ),
        SprintArg::Backlog => None,
    };

    if let Some(parent) = args.parent.as_deref() {
        store
            .get_item(board.id, parent)?
            .ok_or_else(|| anyhow!("parent item not found: {parent}"))?;
    }

    let new = NewItem {
        kind: args.kind.into(),
        title: args.title,
        description: args.desc,
        acceptance: args.accept,
        priority: args.priority,
        points: args.points,
        difficulty: args.difficulty.map(Into::into),
        labels: args.labels,
        external_ref: args.external_ref,
        workspace_id,
        pane_id,
        tab_id: context.as_ref().and_then(|context| context.tab_id.clone()),
        agent_name,
        due_on: args.due,
        estimate_minutes: args.estimate,
        spent_minutes: args.spent,
        goal_item: args.goal_item,
        machine: args.machine,
    };

    guard_new_item(&store, ctx.config, &new)?;
    let mut item = store.create_item(board.id, &new, sprint_id)?;
    if let Some(parent) = args.parent.as_deref() {
        item = store.set_parent(board.id, &item.key, Some(parent))?;
    }

    if args.json {
        println!("{}", serde_json::to_string_pretty(&ShownItem(&item))?);
    } else {
        print_item(&item);
    }

    Ok(())
}

/// Several items as the commands print them in JSON.
fn shown(items: &[Item]) -> Vec<ShownItem<'_>> {
    items.iter().map(ShownItem).collect()
}

/// One item in the output of `item list --json` and `sprint current --json`.
#[derive(Serialize)]
pub(super) struct Listed<'a> {
    #[serde(flatten)]
    item: ShownItem<'a>,
    /// Its place in the Start Queue, as in `item show --json`.
    queued_start: Option<&'a QueuedStart>,
    /// The other Machine that it is at, or on its way to. Few items have one.
    #[serde(skip_serializing_if = "Option::is_none")]
    dispatch: Option<&'a Dispatch>,
    /// How far its agent has come, if that has said so.
    #[serde(skip_serializing_if = "Option::is_none")]
    steps: Option<Steps>,
}

impl<'a> Listed<'a> {
    /// `steps` are those of [`Store::steps`].
    pub(super) fn all(
        items: &'a [Item],
        starts: &'a Starts,
        steps: &HashMap<i64, Steps>,
    ) -> Vec<Self> {
        let listed = items.iter().map(|item| Self {
            item: ShownItem(item),
            queued_start: starts.queue.get(&item.id),
            dispatch: starts.dispatches.get(&item.id),
            steps: steps.get(&item.id).copied(),
        });
        listed.collect()
    }

    /// What the column START says.
    fn start(&self) -> &'static str {
        match self.queued_start {
            Some(queued) if queued.is_starting() => "starting",
            Some(_) => "queued",
            None if self.dispatch.is_some_and(Dispatch::is_starting) => "starting",
            None => "",
        }
    }
}

/// What a board has going on around starting its items, by the id of the item.
pub(super) struct Starts {
    queue: HashMap<i64, QueuedStart>,
    dispatches: HashMap<i64, Dispatch>,
}

impl Starts {
    pub(super) fn of(store: &Store, board: &Board, config: &Config) -> anyhow::Result<Self> {
        let queue = chosen_queue(store, board, config)?.into_iter();
        Ok(Self {
            queue: queue.map(|(_, queued)| (queued.item_id, queued)).collect(),
            dispatches: store.open_dispatches(board.id)?,
        })
    }
}

fn list_items(args: ItemListArgs, ctx: Ctx<'_>) -> anyhow::Result<()> {
    let (store, board) = look_up_board(ctx)?;
    let mut items = if args.ready {
        ready_to_start(&store, &board, ctx.config, args.machine.as_deref())?
    } else {
        let filter = ItemFilter {
            status: None,
            sprint: args.sprint.into(),
            include_archived: args.include_archived,
        };
        store.list_items(board.id, filter)?
    };
    if let Some(status) = args.status.filter(|_| !args.ready) {
        // As on the board: an item in Review is in Blocked while one of its agents waits.
        let status: Status = status.into();
        items.retain(|item| item.column() == status);
    }
    let starts = Starts::of(&store, &board, ctx.config)?;
    let hub = store.hub()?;
    if let Some(machine) = &args.machine {
        items.retain(|item| item.machine.as_ref() == Some(machine));
    }
    if let Some(kind) = args.kind {
        let kind: ItemKind = kind.into();
        items.retain(|item| item.kind == kind);
    }
    if let Some(priority) = args.priority {
        items.retain(|item| item.priority == priority);
    }
    if let Some(difficulty) = args.difficulty {
        let difficulty: Difficulty = difficulty.into();
        items.retain(|item| item.assumed_difficulty() == difficulty);
    }
    for label in &args.labels {
        items.retain(|item| {
            item.labels
                .iter()
                .any(|owned| owned.eq_ignore_ascii_case(label))
        });
    }
    if let Some(text) = &args.text {
        let query = text.to_ascii_lowercase();
        items.retain(|item| {
            let matches = |value: Option<&str>| {
                value
                    .unwrap_or_default()
                    .to_ascii_lowercase()
                    .contains(&query)
            };
            item.key.to_ascii_lowercase().contains(&query)
                || item.title.to_ascii_lowercase().contains(&query)
                || matches(item.description.as_deref())
                || matches(item.acceptance.as_deref())
                || matches(item.external_ref.as_deref())
                || item
                    .labels
                    .iter()
                    .any(|label| label.to_ascii_lowercase().contains(&query))
        });
    }
    if args.overdue {
        let today = ZonedDateTime::now().strftime("%Y-%m-%d").to_string();
        items.retain(|item| {
            !matches!(item.status, Status::Done | Status::Cancelled)
                && item
                    .due_on
                    .as_deref()
                    .is_some_and(|due| due < today.as_str())
        });
    }
    if args.not_ready {
        let config = ctx.config;
        let mut kept = Vec::new();
        for item in items {
            if matches!(item.status, Status::Backlog | Status::Ready)
                && !readiness_problems(&store, &board, config, &item)?.is_empty()
            {
                kept.push(item);
            }
        }
        items = kept;
    }
    if let Some(limit) = args.limit {
        items.truncate(limit);
    }

    let steps = store.steps(board.id)?;
    let listed = Listed::all(&items, &starts, &steps);
    if args.json {
        println!("{}", serde_json::to_string_pretty(&listed)?);
        return Ok(());
    }

    if listed.is_empty() {
        println!("no items");
        return Ok(());
    }

    // Who has one computer never sees this column.
    let machine = |item: &Item| {
        let name = item.machine.as_deref()?;
        Some(match &hub {
            Some(hub) if hub.machine(name).is_none() => format!("{name} (not registered)"),
            _ => name.to_string(),
        })
    };
    let widest = items.iter().filter_map(machine).map(|name| name.len());
    let widest = widest.max().map(|widest| widest.max("MACHINE".len()));
    let machine_column = |name: &str| match widest {
        Some(width) => format!("{name:<width$} "),
        None => String::new(),
    };
    // Neither does whoever says nothing about how hard the items are.
    let has_difficulty = items.iter().any(|item| item.difficulty.is_some());
    let difficulty_column = |name: &str| match has_difficulty {
        true => format!("{name:<6} "),
        false => String::new(),
    };
    println!(
        "{:<6} {:<11} {:<12} {:<4} {:<6} {}{:<8} {}TITLE",
        "KEY",
        "KIND",
        "STATUS",
        "PRI",
        "PTS",
        difficulty_column("DIFF"),
        "START",
        machine_column("MACHINE")
    );
    for line in &listed {
        let item = line.item.0;
        println!(
            "{:<6} {:<11} {:<12} {:<4} {:<6} {}{:<8} {}{}",
            item.key,
            item.kind.as_str(),
            item.column().label(),
            item.priority_label(),
            item.points_label(),
            difficulty_column(item.difficulty.map_or("", Difficulty::as_str)),
            line.start(),
            machine_column(&machine(item).unwrap_or_default()),
            item.title
        );
    }

    Ok(())
}

fn show_item(args: ItemShowArgs, ctx: Ctx<'_>) -> anyhow::Result<()> {
    let Place {
        store,
        board,
        config,
        is_copy,
    } = look_up_board_of(ctx, &args.key)?;
    let config = config.as_ref();
    let item = store
        .get_item(board.id, &args.key)?
        .ok_or_else(|| anyhow!("item not found: {}", args.key))?;
    let events = store.events_for_item(item.id)?;
    let current_rework = CurrentRework::of(&reworks_since_acceptance(&events));
    let (blocked_by, blocks) = store.dependencies_for_item(board.id, &args.key)?;
    let (parent, children) = store.hierarchy_for_item(board.id, &args.key)?;
    let dod = dod_status(&store, config.dod_for(&board.slug), &item)?;
    let (check_round, acceptance_ahead) = check_queue::current_check(&store, config, item.id)?;
    let auto_review = auto_review::current(&store, config, &board)?.remove(&item.id);
    let finalize = store.current_finalize(item.id)?;
    let queue = chosen_queue(&store, &board, config)?.into_iter();
    let mut queue = queue.map(|(_, queued)| queued);
    let queued_start = queue.find(|queued| queued.item_id == item.id);
    let dispatch = store.open_dispatch(item.id)?;
    let elsewhere = store.progress_elsewhere_of(item.id)?;
    let steps = store.steps_of_item(item.id)?;
    // Another Machine does not say which settings its board has.
    let settings = (!is_copy).then_some(config);
    let stages = review_progress(&store, settings, &board, &item)?;
    let completion = store.completion(&item)?;
    let review = store.current_review(item.id)?;
    let follow_ups = store.follow_ups_of_item(item.id)?;
    let origin = store.origin_of_item(item.id)?;
    let arrived = arrived_reports(&store, &board)?.remove(&item.id);
    let verdicts = review.as_ref().map(|review| review.criteria.as_slice());
    let acceptance = Acceptance::read(item.acceptance.as_deref(), verdicts.unwrap_or_default());
    let dor = if config.dor_for(&board.slug).is_active() {
        let problems = readiness_problems(&store, &board, config, &item)?;
        let problems: Vec<String> = problems.iter().map(Message::to_string).collect();
        Some(serde_json::json!({ "ready": problems.is_empty(), "problems": problems }))
    } else {
        None
    };

    if args.json {
        let mut payload = serde_json::json!({
            "item": ShownItem(&item),
            "completion_report": completion,
            "arrived_report": arrived,
            "review": review,
            "criteria": acceptance.criteria().collect::<Vec<_>>(),
            "dod": dod,
            "check_round": check_round,
            "acceptance_ahead": acceptance_ahead,
            "auto_review": auto_review,
            "rework": current_rework.as_ref().map(|current| serde_json::json!({
                "at": &current.latest.at,
                "by": current.latest.by_name(),
                "kind": current.latest.kind,
                "reason": &current.latest.reason,
                "count": current.count,
            })),
            "automatic_acceptance": automatic_acceptance(&events),
            "finalize": finalize,
            "extra_changes": ExtraChanges::in_history(&events),
            "queued_start": queued_start,
            "dispatch": dispatch,
            "saved_progress": elsewhere.saved,
            "follow_ups": follow_ups,
            "follow_up_of": origin,
            "dor": dor,
            "events": events,
            "dependencies": {
                "blocked_by": blocked_by.iter().map(|item| &item.key).collect::<Vec<_>>(),
                "blocks": blocks.iter().map(|item| &item.key).collect::<Vec<_>>(),
            },
            "hierarchy": {
                "parent": parent.as_ref().map(|item| &item.key),
                "children": children.iter().map(|item| &item.key).collect::<Vec<_>>(),
            },
        });
        if let Some(steps) = steps {
            payload["steps"] = serde_json::to_value(steps)?;
        }
        if let Some(stages) = stages {
            payload["stages"] = serde_json::to_value(stages)?;
        }
        println!("{}", serde_json::to_string_pretty(&payload)?);
        return Ok(());
    }

    print_item(&item);
    if let Some(current) = &current_rework {
        let at = local_time(&current.latest.at);
        let header = current.latest.summary_en(&at, current.count);
        println!("  rework:      {header}");
        let reason = current.latest.reason.trim();
        if !reason.is_empty() {
            println!("{}", indent(reason));
        }
    }
    if let Some(wait) = item.agent_wait() {
        println!("  blocked:     {}", standing(wait, &item.key));
    }
    if let Some(description) = &item.description {
        println!("  description: {description}");
    }
    if acceptance.is_judged() {
        println!("  acceptance ({}):", acceptance.summary());
        for part in &acceptance.parts {
            print_acceptance_part(part);
        }
    } else if let Some(acceptance) = &item.acceptance {
        println!("  acceptance:  {acceptance}");
    }
    if !item.labels.is_empty() {
        println!("  labels:      {}", item.labels.join(", "));
    }
    if let Some(machine) = &item.machine {
        let presence = store
            .hub()?
            .map(|hub| hub.presence(machine, Timestamp::now()));
        let presence = presence.map(|presence| format!(" ({})", presence_text(presence)));
        println!("  machine:     {machine}{}", presence.unwrap_or_default());
    }
    if let Some(chosen) = queued_start.as_ref().and_then(QueuedStart::chosen) {
        println!("  machine:     {chosen}");
    }
    if let Some(agent) = &item.agent_name {
        println!("  agent:       {agent}");
    }
    if let Some(arrived) = &arrived {
        let state = match &arrived.problem {
            Some(problem) => format!("{problem}; `item take-in {}` tries again now", item.key),
            None => format!("has arrived from {} and is being taken in", arrived.machine),
        };
        println!("  report:      {state}");
    }
    if let Some(queued) = &queued_start {
        println!("  start:       {} ({})", queued.standing(), queued.agent);
        if let Some(way_out) = queued.if_merged_unseen(&item.key) {
            println!("               {way_out}");
        }
    }
    // The copy of a board of another Machine does not have the Saved Progress, which stays on
    // its Main Machine.
    if !is_copy
        && let Some(standing) = saved_progress::standing(&elsewhere, dispatch.as_ref(), as_of)
    {
        println!("  progress:    {standing}");
    }
    if let Some(steps) = steps {
        println!("  steps:       {steps}");
    }
    if let Some(stages) = stages {
        println!("  stage:       {}", stages.standing());
    }
    let checks_elsewhere = dispatch.as_ref().and_then(|dispatch| dispatch.check);
    if let Some(dispatch) = dispatch.filter(Dispatch::is_starting) {
        let lasted = Timestamp::now().duration_since(dispatch.dispatched_at);
        println!(
            "  start:       dispatched to {} {} ago; its agent has not started yet",
            dispatch.machine,
            format_lasted(lasted)
        );
    }
    if let Some(base) = &item.base_branch {
        println!("  base branch: {base}");
    }
    if item.goal_item {
        println!("  sprint goal: yes");
    }
    if let Some(problems) = dor
        .as_ref()
        .and_then(|dor| dor["problems"].as_array())
        .filter(|problems| !problems.is_empty())
    {
        let problems: Vec<&str> = problems.iter().filter_map(|value| value.as_str()).collect();
        println!("  not ready:   {}", problems.join(", "));
    }
    if item.archived_at.is_some() {
        println!("  archived:    yes");
    }
    if let Some(due) = &item.due_on {
        println!("  due:         {due}");
    }
    if let Some(minutes) = item.estimate_minutes {
        println!("  estimate:    {minutes} min");
    }
    if let Some(minutes) = item.spent_minutes {
        println!("  spent:       {minutes} min");
    }
    if !blocked_by.is_empty() {
        println!(
            "  blocked by:  {}",
            blocked_by
                .iter()
                .map(|item| item.key.as_str())
                .collect::<Vec<_>>()
                .join(", ")
        );
    }
    if !blocks.is_empty() {
        println!(
            "  blocks:      {}",
            blocks
                .iter()
                .map(|item| item.key.as_str())
                .collect::<Vec<_>>()
                .join(", ")
        );
    }
    if let Some(parent) = &parent {
        println!("  parent:      {}", parent.key);
    }
    if let Some(origin) = &origin {
        println!("  from:        follow-up #{} of {}", origin.id, origin.item);
    }
    if !children.is_empty() {
        println!(
            "  children:    {}",
            children
                .iter()
                .map(|item| item.key.as_str())
                .collect::<Vec<_>>()
                .join(", ")
        );
    }

    if let Some(ahead) = acceptance_ahead {
        println!("  dod checks:  queued to be checked ({ahead} ahead)");
    } else if let Some(round) = &check_round {
        let state = round.label().trim_start_matches("checks ");
        println!("  dod checks:  {state}{}", in_brackets(round.detail()));
    } else if let Some(checks) = checks_elsewhere {
        let (state, detail) = (checks.label(), checks.detail());
        println!("  dod checks:  {state}{}", in_brackets(detail));
    }
    let queued = finalize.as_ref().filter(|round| round.is_queued());
    // The place in the queue says more than that the item is being accepted.
    if let Some(review) = auto_review.as_ref().filter(|_| queued.is_none()) {
        let detail = review
            .detail()
            .map(|(template, value)| (template, waiting_commands_in(&value, &item.key)));
        println!(
            "  auto review: {}{}",
            review.step.label(),
            in_brackets(detail)
        );
    }
    if let Some(event) = automatic_acceptance(&events) {
        let grounds = event.note.as_deref().unwrap_or("review approved");
        println!("  accepted:    automatically ({grounds})");
    }
    if let Some(queued) = queued {
        println!("  finalize:    {}", queued.standing());
        if let Some(note) = queued.waits_prepared().and_then(|it| it.note.as_ref()) {
            println!("               {}", waiting_commands_in(note, &item.key));
        }
    }
    if let Some(finalize) = finalize.filter(ItemFinalize::has_stopped) {
        let why = finalize.stopped_because();
        println!("  finalize:    {} ({why})", finalize.label());
    }
    if !dod.is_empty() {
        let commit = dod
            .checked_commit
            .as_deref()
            .map(|commit| format!(", checked on commit {}", short_commit(commit)));
        println!(
            "  definition of done ({}{}):",
            dod.summary(),
            commit.unwrap_or_default()
        );
        for entry in &dod.entries {
            let mut sources = Vec::new();
            if let Some(met) = entry.review {
                sources.push(format!("review {}", if met { "met" } else { "unmet" }));
            }
            if let Some(passed) = entry.check_passed {
                let passed = if passed { "passed" } else { "failed" };
                let machine = entry.check_machine.as_deref();
                let machine = machine.map(|machine| format!(" on {machine}"));
                sources.push(format!("check {passed}{}", machine.unwrap_or_default()));
            }
            let sources = if sources.is_empty() {
                String::new()
            } else {
                format!("  ({})", sources.join(", "))
            };
            println!("    {} {}{sources}", entry.mark(), entry.text);
            if let Some(failure) = &entry.check_failure {
                println!("        {}", failure.summary());
                for line in failure.output.lines() {
                    println!("        | {line}");
                }
            }
        }
    }

    let mut current_report = None;
    match &completion {
        Some(Completion::Reported {
            event_id,
            at,
            summary,
        }) => {
            current_report = Some(*event_id);
            println!("  completion report ({at}):");
            println!("{}", indent(summary));
        }
        Some(Completion::Missing) => {
            println!("  completion report: none; the agent stopped without reporting completion");
        }
        None => {}
    }
    if let Some(review) = &review
        && review.state != ReviewState::Cancelled
    {
        let state = review.state.label();
        println!("  review:      {state} · {}", review.reviewer());
        if let Some(shortage) = &review.instead_of {
            println!("    fallback: {}", shortage.message());
        }
        if let Some(note) = &review.note {
            println!("{}", indent(&waiting_commands_in(note, &item.key)));
        }
    }
    if !follow_ups.is_empty() {
        println!("  follow-ups:");
        for follow_up in &follow_ups {
            print_follow_up(follow_up, 4);
        }
    }

    println!("  events:");
    if events.is_empty() {
        println!("    (none)");
    } else {
        for mut event in events {
            let verdict = review.as_ref().is_some_and(|it| it.is_recorded_in(&event));
            if Some(event.id) == current_report || verdict {
                // Printed in full above.
                event.note = None;
            }
            print_event(&event, &item.key, config);
        }
    }

    Ok(())
}

/// An acceptance criterion with the Reviewer's verdict, or the text around them.
fn print_acceptance_part(part: &AcceptancePart) {
    match part {
        AcceptancePart::Context(text) => println!("    {}", hanging(text, 4)),
        AcceptancePart::Criterion(criterion) => {
            let at = 4 + criterion.indent;
            let text = hanging(&criterion.text, at + 4);
            println!("{:at$}{} {text}", "", criterion.mark());
            if let Some(note) = &criterion.note {
                println!("{:at$}    note: {}", "", hanging(note, at + 4));
            }
        }
    }
}

/// The Completion Report that `item move` carries, if any.
fn completion_summary(args: &ItemMoveArgs) -> anyhow::Result<Option<String>> {
    if args.summary.is_none() && args.summary_file.is_none() {
        if !args.follow_ups.is_empty() {
            return Err(anyhow!(
                "--follow-up goes with a Completion Report; use \
                 `item move KEY review --summary \"...\" --follow-up \"...\"`"
            ));
        }
        return Ok(None);
    }
    // Check this before reading: stdin may not even be piped.
    if args.key.is_none() || args.status.map(Status::from) != Some(Status::Review) {
        return Err(anyhow!(
            "a Completion Report belongs to one item in Review; use `item move KEY review --summary \"...\"`"
        ));
    }
    match &args.summary_file {
        Some(path) => read_text_file(path).map(Some),
        None => Ok(args.summary.clone()),
    }
}

/// What [`leftovers`] has begun, in a process of its own.
fn end_leftovers(args: ItemEndLeftoversArgs, ctx: Ctx<'_>) -> anyhow::Result<()> {
    let mut store = Store::open_default().context("open scrum database")?;
    // An item that was dispatched to this computer has programs here as well.
    let board = resolve_own_board(&mut store, ctx)?;
    let programs = serde_json::from_str(&args.programs).context("read the programs")?;
    leftovers::end(&mut store, ctx.config, &board, &args.key, programs);
    Ok(())
}

/// Bring the work of another Machine into Review, for a human or in the tab that was opened for
/// it.
fn take_in(args: ItemTakeInArgs, ctx: Ctx<'_>) -> anyhow::Result<()> {
    let mut store = Store::open_default().context("open scrum database")?;
    let board = resolve_board(&mut store, ctx)?.board;
    let (config, key) = (ctx.config, &args.key);
    println!("taking in what another machine has done for {key}…");
    let taken_in = match args.attempt {
        Some(attempt) => take_in_arrived(&mut store, &board, config, key, attempt)?,
        None => Some(take_in_by_hand(&mut store, &board, config, key)?),
    };
    let outcome = match taken_in {
        Some(TakenIn::InReview(outcome)) => outcome,
        Some(TakenIn::NotUsed(why)) => {
            println!("{key} stays as it is: {why}");
            return Ok(());
        }
        None => {
            println!("nothing is left to take in for {key}");
            return Ok(());
        }
    };
    for warning in &outcome.warnings {
        eprintln!("warning: {warning}");
    }
    warn_left_open(&outcome.left_open);
    println!("{key} is in Review with its Completion Report");
    print_notices(&outcome.review_notices, None, false);
    Ok(())
}

fn move_item(args: ItemMoveArgs, ctx: Ctx<'_>) -> anyhow::Result<()> {
    let summary = completion_summary(&args)?;
    let mut store = Store::open_default().context("open scrum database")?;
    // Reporting completion is up to the agent, wherever it is.
    let (board, config) = match (&args.key, args.status.map(Status::from)) {
        (Some(key), Some(Status::Review)) => resolve_board_of(&mut store, ctx, key)?,
        _ => (
            resolve_board(&mut store, ctx)?.board,
            Cow::Borrowed(ctx.config),
        ),
    };
    let config = config.as_ref();
    let options = MoveOptions {
        force: args.force,
        say_ahead: Some(|ahead| {
            eprintln!("waiting for other checks on this computer: {ahead} ahead");
        }),
        ..MoveOptions::default()
    };

    let outcome = match (&args.key, args.status, args.to) {
        (Some(key), Some(status), None) if args.keys.is_empty() => match &summary {
            Some(summary) => report_completion(
                &mut store,
                &board,
                config,
                key,
                NewReport {
                    summary,
                    follow_ups: &args.follow_ups,
                },
                options,
                own_pane_id().as_deref(),
            )
            .map_err(|error| waiting_command(error, key))?,
            None => move_one(&mut store, &board, config, key, status.into(), options)
                .map_err(|error| waiting_command(error, key))?,
        },
        (None, None, Some(to)) if !args.keys.is_empty() => {
            move_many(&mut store, &board, config, &args.keys, to.into(), options)?
        }
        _ => {
            return Err(anyhow!(
                "use `item move KEY STATUS` or `item move --to STATUS --key KEY ...`"
            ));
        }
    };

    for warning in &outcome.warnings {
        eprintln!("warning: {warning}");
    }
    warn_left_open(&outcome.left_open);
    if let Some(started) = &outcome.finalize_started {
        let key = &started.key;
        if args.json {
            let item = store
                .get_item(board.id, key)?
                .ok_or_else(|| anyhow!("item not found: {key}"))?;
            println!("{}", serde_json::to_string_pretty(&ShownItem(&item))?);
            eprintln!("finalize started for {key} as {}", started.agent_name);
        } else {
            println!("finalize started for {key} as {}", started.agent_name);
            println!("the item stays in Review until `item finalize finish` succeeds");
            if let Some(branch) = &started.branch {
                println!("branch:    {branch}");
            }
            if let Some(path) = &started.worktree_path {
                println!("worktree:  {path}");
            }
        }
        return Ok(());
    }

    if let (Some(queued), Some(key)) = (&outcome.merge_queued, &args.key) {
        if args.json {
            let item = store.get_item(board.id, key)?;
            let item = item.as_ref().map(ShownItem);
            println!("{}", serde_json::to_string_pretty(&item)?);
            eprintln!("{key} is accepted; {}", queued.standing());
        } else {
            println!("{key} is accepted; {}", queued.standing());
            println!(
                "its finalizer starts by itself; `item finalize cancel {key}` keeps it in Review"
            );
        }
        print_notices(&outcome.review_notices, None, args.json);
        return Ok(());
    }

    if args.json {
        if args.key.is_some() {
            println!(
                "{}",
                serde_json::to_string_pretty(&ShownItem(&outcome.items[0]))?
            );
        } else {
            println!("{}", serde_json::to_string_pretty(&shown(&outcome.items))?);
        }
    } else {
        for (key, results) in &outcome.dod_checks {
            let passed = results.iter().filter(|result| result.passed).count();
            println!("{key}: {passed}/{} DoD checks passed", results.len());
        }
        for item in &outcome.items {
            if let Some(machine) = &outcome.reported_to {
                println!(
                    "{} is finished here; the Completion Report goes to {machine} with the \
                     commits, as soon as the hub can be reached",
                    item.key
                );
            } else if summary.is_some() {
                println!("{} is in Review; Completion Report saved", item.key);
                if !args.follow_ups.is_empty() {
                    print_recorded(&item.key, &store.follow_ups_of_item(item.id)?);
                }
            } else {
                println!("{} moved to {}", item.key, item.column().label());
            }
        }
    }
    print_notices(&outcome.review_notices, None, args.json);
    Ok(())
}

pub(super) fn warn_left_open(left_open: &LeftOpen) {
    for message in left_open.messages() {
        eprintln!("warning: {message}");
    }
}

fn check(args: ItemCheckArgs, ctx: Ctx<'_>) -> anyhow::Result<()> {
    let mut store = Store::open_default().context("open scrum database")?;
    let (board, config) = resolve_board_of(&mut store, ctx, &args.key)?;
    let config = config.as_ref();
    let key = &args.key;
    let mut out = if args.json {
        output::stderr()
    } else {
        output::stdout()
    };
    let caller = own_pane_id();
    let request = match args.round {
        Some(id) => CheckRequest::Round(id),
        None => CheckRequest::ByHand { all: args.all },
    };
    let run = check_item(
        &mut store,
        &board,
        config,
        key,
        request,
        caller.as_deref(),
        &mut out,
    );
    let run = match (run, args.round) {
        (Err(error), Some(_)) => {
            // Automatic Review stops then, and tells the human.
            eprintln!("error: {error:#}");
            return auto_review::after_checks(&mut store, &board, config, key, &mut out);
        }
        (Ok(CheckRun::Paused), _) => return Ok(()),
        (run, _) => run?,
    };
    let CheckRun::Finished {
        results,
        not_run,
        void,
        warning,
        alive,
    } = run
    else {
        eprintln!("{key}: this check round is over; `item check {key}` runs the checks by hand");
        return Ok(());
    };
    if let Some(warning) = &warning {
        eprintln!("warning: {warning}");
    }

    let failed = results.iter().filter(|result| !result.passed).count();
    let total = results.len() + not_run.len();
    let commit = results.iter().find_map(|result| result.commit.as_deref());
    if args.json {
        let payload = serde_json::json!({
            "key": key,
            "passed": failed == 0,
            "commit": commit,
            "results": results,
            "not_run": not_run,
        });
        println!("{}", serde_json::to_string_pretty(&payload)?);
    } else {
        println!(
            "\n{key}: {}/{} DoD checks passed{}",
            results.len() - failed,
            total,
            commit
                .map(|commit| format!(" on commit {}", short_commit(commit)))
                .unwrap_or_default()
        );
    }
    if args.round.is_some() {
        auto_review::after_checks(&mut store, &board, config, key, &mut out)?;
        drop(alive);
        return Ok(());
    }
    drop(alive);
    let herdr = Herdr::new();
    let progress = auto_review::after_checks_by_hand(&mut store, &herdr, &board, config, key);
    print_notices(&progress.notices, None, args.json);
    let undelivered = announce(&store, &board, config, Undelivered::LeaveToSync);
    for warning in progress.warnings.iter().chain(&undelivered) {
        eprintln!("warning: {warning}");
    }
    if failed == 0 {
        if let Some(why) = void {
            eprintln!("warning: {why}");
        }
        return Ok(());
    }
    // The agent may have reported it meanwhile.
    let item = store.get_item(board.id, key)?;
    if item.is_some_and(|item| item.status != Status::Review) {
        return Err(anyhow!(
            "{key} fails {failed} of {total} DoD checks; fix that, commit, and run \
             `item check {key}` again"
        ));
    }
    // Automatic Review may have waited for these very results.
    if !progress.notices.is_empty() {
        return Err(anyhow!("{key} fails {failed} of {total} DoD checks"));
    }
    Err(anyhow!(
        "{key} fails {failed} of {total} DoD checks and stays in Review; \
         `item rework {key} REASON` returns it to its agent"
    ))
}

/// `chosen` is what there is to say about the Machine if the queue chose this computer.
pub(super) fn print_start(outcome: &StartOutcome, chosen: Option<&Message>) {
    if outcome.dry_run {
        println!("dry run for {} (no changes)", outcome.key);
        if let Some(chosen) = chosen {
            println!("machine: {chosen}");
        }
        println!("agent: {}", outcome.agent_name);
        if !outcome.agent_args.is_empty() {
            println!("agent args: {}", outcome.agent_args.join(" "));
        }
        println!("mode: {}", outcome.workspace_mode);
        if let Some(earlier_work) = &outcome.earlier_work {
            println!("earlier: {earlier_work}");
        }
        if let Some(warning) = &outcome.warning {
            println!("warning: {warning}");
        }
        if let Some(branch) = &outcome.branch {
            println!("branch: {branch}");
        }
        if let Some(base) = &outcome.base_branch {
            println!("base branch: {base}");
        }
        if let Some(setup) = &outcome.setup {
            println!("setup: {setup}");
        }
        println!("workspace label: {}", outcome.workspace_label);
        println!("tab label:       {}", outcome.tab_label);
        println!("prompt:\n{}", outcome.prompt);
        return;
    }

    println!("started {} as {}", outcome.key, outcome.agent_name);
    if let Some(chosen) = chosen {
        println!("machine:   {chosen}");
    }
    if !outcome.agent_args.is_empty() {
        println!("agent args: {}", outcome.agent_args.join(" "));
    }
    println!("mode:      {}", outcome.workspace_mode);
    if let Some(earlier_work) = &outcome.earlier_work {
        println!("earlier:   {earlier_work}");
    }
    if let Some(warning) = &outcome.warning {
        println!("warning:   {warning}");
    }
    if let Some(branch) = &outcome.branch {
        println!("branch:    {branch}");
    }
    if let Some(base) = &outcome.base_branch {
        println!("base:      {base}");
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
    if let Some(error) = &outcome.prompt_error {
        println!("warning: {error}");
    }
}

fn rework(args: ItemReworkArgs, ctx: Ctx<'_>) -> anyhow::Result<()> {
    let reason = text_argument("REASON", args.reason, args.from_file)?;

    let mut store = Store::open_default().context("open scrum database")?;
    let board = resolve_board(&mut store, ctx)?.board;
    let chooses_agent = args.agent.is_some() || !args.agent_args.is_empty();
    let mut options = StartOptions::from_config(ctx.config, &board, args.agent)?;
    options.force = args.force;
    if !args.agent_args.is_empty() {
        options.agent_args = args.agent_args.into();
    }
    let rework = NewRework {
        by: ReworkBy::Human,
        kind: Some(ReworkKind::Human),
        agent_kind: None,
        reason: &reason,
        commit: None,
        unmerged_base: None,
    };
    let key = &args.key;
    let outcome = rework_item(
        &mut store,
        &board,
        ctx.config,
        key,
        rework,
        &options,
        // A setup can take minutes. stdout is for the result.
        &mut |step| eprintln!("{key}: {step}"),
    )
    .map_err(|error| waiting_command(error, key))?;

    if args.json {
        println!("{}", serde_json::to_string_pretty(&outcome)?);
    } else {
        let (status, agent) = (outcome.item.column().label(), &outcome.agent);
        match (&outcome.started, &outcome.machine) {
            (_, Some(machine)) => {
                println!("{key} is {status} again; {machine} gets the reason and goes on with it");
            }
            _ if outcome.handed_over_from.is_some() => {
                let from = outcome.handed_over_from.as_deref().unwrap_or_default();
                println!(
                    "{key} is {status} again and first in the start queue: {from} is away, so \
                     another machine gets the reason and goes on with it"
                );
            }
            (None, None) => println!("{key} is {status} again; sent the reason to {agent}"),
            (Some(started), None) => {
                println!("{key} is {status} again; started {agent} with the reason");
                if let Some(path) = &started.worktree_path {
                    println!("worktree: {path}");
                }
            }
        }
    }
    for warning in &outcome.warnings {
        eprintln!("warning: {warning}");
    }
    if let (true, Some(machine)) = (chooses_agent, &outcome.machine) {
        eprintln!(
            "warning: the choice of an agent has no effect: {machine} goes on with the one that \
             has done the work, or starts another one of that kind"
        );
    }
    if let Some(started) = &outcome.started {
        warn_left_open(&started.left_open);
    }
    Ok(())
}

fn prompt(args: ItemPromptArgs, ctx: Ctx<'_>) -> anyhow::Result<()> {
    let message = text_argument("MESSAGE", args.message.clone(), args.from_file.clone())?;

    let mut store = Store::open_default().context("open scrum database")?;
    let board = resolve_board(&mut store, ctx)?.board;
    let sent = send_prompt(&mut store, &board, &args.key, &message, args.capture)?;
    let outcome = match sent {
        Prompted::Arrived(outcome) => outcome,
        Prompted::PassedOn(sent) => return passed_on(&sent, &args),
    };

    if args.json {
        let payload = serde_json::json!({
            "key": outcome.key,
            "agent": outcome.agent_name,
            "chars": outcome.chars,
            "preview": outcome.preview,
            "event": "prompted",
            "captured": outcome.captured,
            "capture_error": outcome.capture_error,
        });
        println!("{}", serde_json::to_string_pretty(&payload)?);
    } else {
        println!(
            "sent {} chars to {} ({})",
            outcome.chars, outcome.agent_name, outcome.key
        );
        if let Some(captured) = &outcome.captured {
            println!(
                "captured {} chars of agent output",
                captured.chars().count()
            );
        }
        if let Some(error) = &outcome.capture_error {
            eprintln!("warning: could not capture agent output: {error}");
        }
    }

    Ok(())
}

/// The agent is on another machine. Nobody knows yet whether it gets the message.
fn passed_on(sent: &PassedOn, args: &ItemPromptArgs) -> anyhow::Result<()> {
    let not_captured = args.capture.map(|_| {
        let machine = &sent.machine;
        format!("the agent is on {machine}, and its output stays there")
    });
    if args.json {
        let payload = serde_json::json!({
            "key": sent.key,
            "agent": sent.agent_name,
            "machine": sent.machine,
            "online": match sent.presence {
                Presence::Online => Some(true),
                Presence::Offline(_) => Some(false),
                _ => None,
            },
            "chars": sent.chars,
            "preview": sent.preview,
            "event": "prompted",
            "captured": null,
            "capture_error": not_captured,
        });
        println!("{}", serde_json::to_string_pretty(&payload)?);
        return Ok(());
    }
    println!("{}", sent.message());
    if let Some(why) = not_captured {
        eprintln!("warning: could not capture agent output: {why}");
    }
    Ok(())
}

/// The text that a command takes as the argument `name` or from a file.
fn text_argument(
    name: &str,
    text: Option<String>,
    from_file: Option<String>,
) -> anyhow::Result<String> {
    match (text, from_file) {
        (Some(_), Some(_)) => Err(anyhow!("provide either {name} or --from-file, not both")),
        (Some(text), None) => Ok(text),
        (None, Some(path)) => read_text_file(&path),
        (None, None) => Err(anyhow!("provide {name} or --from-file")),
    }
}

pub(super) fn read_text_file(path: &str) -> anyhow::Result<String> {
    if path == "-" {
        std::io::read_to_string(std::io::stdin()).context("read stdin")
    } else {
        std::fs::read_to_string(path).with_context(|| format!("read {path}"))
    }
}

fn focus(args: ItemFocusArgs, ctx: Ctx<'_>) -> anyhow::Result<()> {
    let mut place = look_up_focus_board(ctx)?;
    let copy = place
        .local
        .as_mut()
        .map(|(local, joined)| CopyHere { local, joined });
    let focused = focus_item(
        &mut place.store,
        &Herdr::new(),
        &place.board,
        &args.key,
        copy,
    );
    let nowhere = match focused {
        Err(FocusError::Nowhere(nowhere)) if nowhere.is_elsewhere() => nowhere,
        focused => {
            let focused = focused?;
            return print_focused(args.json, &focused, &focused.message());
        }
    };
    let (store, seen_on) = match &mut place.local {
        Some((local, joined)) => (local, SeenOn::Copy(joined)),
        None => (&mut place.store, SeenOn::OwnBoard(&place.board)),
    };
    let asking = focus_elsewhere::ask(store, seen_on, nowhere)?;
    // It can take half a minute.
    eprintln!("{}", asking.message());
    let shown = focus_elsewhere::wait(store, ctx.config, &asking)?;
    print_focused(args.json, &shown, &shown.message())
}

fn print_focused(json: bool, focused: &impl Serialize, message: &Message) -> anyhow::Result<()> {
    if json {
        println!("{}", serde_json::to_string_pretty(focused)?);
    } else {
        println!("{message}");
    }
    Ok(())
}

fn link(args: ItemLinkArgs, ctx: Ctx<'_>) -> anyhow::Result<()> {
    if args.workspace.is_none() && args.pane.is_none() && args.tab.is_none() && args.agent.is_none()
    {
        return Err(anyhow!(
            "provide at least one of --workspace, --pane, --tab or --agent"
        ));
    }

    let mut store = Store::open_default().context("open scrum database")?;
    let board = resolve_board(&mut store, ctx)?.board;
    let herdr = Herdr::new();
    let item = link_item(
        &mut store,
        &herdr,
        board.id,
        &args.key,
        args.workspace.as_deref(),
        args.pane.as_deref(),
        args.tab.as_deref(),
        args.agent.as_deref(),
    )?;
    refresh_item_badges(
        &herdr,
        &store,
        &item,
        mode_of_the_work_in(&store, &board, ctx.config, &item),
    );

    if args.json {
        println!("{}", serde_json::to_string_pretty(&ShownItem(&item))?);
    } else {
        println!(
            "{} linked to workspace={} tab={} pane={} agent={}",
            item.key,
            item.workspace_id.as_deref().unwrap_or("-"),
            item.tab_id.as_deref().unwrap_or("-"),
            item.pane_id.as_deref().unwrap_or("-"),
            item.agent_name.as_deref().unwrap_or("-")
        );
    }

    Ok(())
}

fn unlink(args: ItemUnlinkArgs, ctx: Ctx<'_>) -> anyhow::Result<()> {
    let mut store = Store::open_default().context("open scrum database")?;
    let board = resolve_board(&mut store, ctx)?.board;
    let existing = store
        .get_item(board.id, &args.key)?
        .ok_or_else(|| anyhow!("item not found: {}", args.key))?;
    let herdr = Herdr::new();
    let mode = ctx.config.workspace_mode_for(&board.slug);

    let item = store.unlink_item(board.id, &args.key)?;
    warn_left_open(&release_items(
        &herdr,
        &store,
        &board,
        &[existing],
        ctx.config,
    ));
    refresh_workspace_summary(&herdr, &store, &board, mode);

    if args.json {
        println!("{}", serde_json::to_string_pretty(&ShownItem(&item))?);
    } else {
        println!("{} unlinked", item.key);
    }

    Ok(())
}

fn take_back(args: ItemTakeBackArgs, ctx: Ctx<'_>) -> anyhow::Result<()> {
    let mut store = Store::open_default().context("open scrum database")?;
    let board = resolve_board(&mut store, ctx)?.board;
    let taken = take_back::take_back(&mut store, &board, ctx.config, &args.keys)?;
    if args.json {
        match &taken.items[..] {
            [item] => println!("{}", serde_json::to_string_pretty(&ShownItem(item))?),
            items => println!("{}", serde_json::to_string_pretty(&shown(items))?),
        }
    } else {
        for from in &taken.from {
            let TakeBack { item, machine, .. } = from;
            println!("{} is taken back from {machine}", item.key);
            for point in from.consequences(format_lasted, as_of) {
                println!("  - {point}");
            }
            for (_, note) in taken.saved.iter().filter(|(key, _)| *key == item.key) {
                println!("  - {note}");
            }
        }
    }
    start_queue::print_progress(&taken.progress, args.json);
    Ok(())
}

/// The item, after what the human should know about it.
fn saved(edited: EditedItem) -> Item {
    if let Some(warning) = &edited.warning {
        eprintln!("warning: {warning}");
    }
    edited.item
}

fn edit(args: ItemEditArgs, ctx: Ctx<'_>) -> anyhow::Result<()> {
    let mut store = Store::open_default().context("open scrum database")?;
    let board = resolve_board(&mut store, ctx)?.board;
    let item = store
        .get_item(board.id, &args.key)?
        .ok_or_else(|| anyhow!("item not found: {}", args.key))?;

    let has_field_flags = args.title.is_some()
        || args.kind.is_some()
        || args.points.is_some()
        || args.priority.is_some()
        || args.desc.is_some()
        || args.accept.is_some()
        || !args.labels.is_empty()
        || args.clear_points
        || args.difficulty.is_some()
        || args.clear_difficulty
        || args.clear_desc
        || args.clear_accept
        || args.clear_labels
        || args.external_ref.is_some()
        || args.clear_external_ref
        || args.due.is_some()
        || args.clear_due
        || args.estimate.is_some()
        || args.clear_estimate
        || args.spent.is_some()
        || args.clear_spent
        || args.machine.is_some()
        || args.clear_machine
        || args.base_branch.is_some()
        || args.clear_base_branch;
    let has_parent_flags = args.parent.is_some() || args.clear_parent;
    let caller = own_pane_id();
    let parent = if args.clear_parent {
        None
    } else {
        args.parent.as_deref()
    };

    let updated = if has_field_flags {
        /// `None` leaves the field as it is.
        fn field<T>(clear: bool, value: Option<T>) -> Option<Option<T>> {
            if clear { Some(None) } else { value.map(Some) }
        }
        let labels = if args.clear_labels {
            Some(Vec::new())
        } else {
            Some(args.labels).filter(|labels| !labels.is_empty())
        };
        let edit = ItemEdit {
            title: args.title,
            kind: args.kind.map(Into::into),
            priority: args.priority,
            points: field(args.clear_points, args.points),
            difficulty: field(args.clear_difficulty, args.difficulty.map(Into::into)),
            description: field(args.clear_desc, args.desc),
            acceptance: field(args.clear_accept, args.accept),
            labels,
            external_ref: field(args.clear_external_ref, args.external_ref),
            due_on: field(args.clear_due, args.due),
            estimate_minutes: field(args.clear_estimate, args.estimate),
            spent_minutes: field(args.clear_spent, args.spent),
            machine: field(args.clear_machine, args.machine),
            base_branch: field(args.clear_base_branch, args.base_branch),
            parent: has_parent_flags.then(|| parent.map(str::to_string)),
        };
        let edited = update_item(
            &mut store,
            &board,
            ctx.config,
            &args.key,
            &edit,
            caller.as_deref(),
        )?;
        saved(edited)
    } else if has_parent_flags {
        store.set_parent(board.id, &item.key, parent)?
    } else if args.goal_item || args.no_goal_item {
        item
    } else {
        saved(edit_item_interactive(
            &mut store,
            &board,
            ctx.config,
            &args.key,
            caller.as_deref(),
        )?)
    };
    let updated = if args.goal_item || args.no_goal_item {
        store.set_goal_item(board.id, &updated.key, args.goal_item)?
    } else {
        updated
    };

    refresh_item_badges(
        &Herdr::new(),
        &store,
        &updated,
        mode_of_the_work_in(&store, &board, ctx.config, &updated),
    );

    if args.json {
        println!("{}", serde_json::to_string_pretty(&ShownItem(&updated))?);
    } else {
        print_item(&updated);
    }

    Ok(())
}

fn block(args: ItemBlockArgs, ctx: Ctx<'_>) -> anyhow::Result<()> {
    let mut store = Store::open_default().context("open scrum database")?;
    let (board, config) = resolve_board_of(&mut store, ctx, &args.key)?;
    let config = config.as_ref();
    let item = block_item(
        &mut store,
        &board,
        config,
        &args.key,
        args.reason.as_deref(),
        own_pane_id().as_deref(),
    )?;
    // It makes room for another one.
    start_queue::go_on(&mut store, &board, config, args.json);
    let herdr = Herdr::new();
    let mode = config.workspace_mode_for(&board.slug);
    refresh_workspace_summary(&herdr, &store, &board, mode);

    if args.json {
        println!("{}", serde_json::to_string_pretty(&ShownItem(&item))?);
    } else {
        match &args.reason {
            Some(reason) => println!("{} blocked: {reason}", item.key),
            None => println!("{} blocked", item.key),
        }
    }

    Ok(())
}

fn transfer(args: ItemTransferArgs, ctx: Ctx<'_>) -> anyhow::Result<()> {
    let mut store = Store::open_default().context("open scrum database")?;
    let source_board = resolve_board(&mut store, ctx)?.board;
    let target = board_named(&store, &args.to_board)?;
    guard_own(&store, &target)?;
    let source_item = store
        .get_item(source_board.id, &args.key)?
        .ok_or_else(|| anyhow!("item not found: {}", args.key))?;

    let target_item = if args.copy {
        let (copy, refusal) = copy_item(&mut store, ctx.config, &source_board, &target, &args.key)?;
        if let Some(refusal) = refusal {
            eprintln!("warning: the copy is not assigned to a machine: {refusal}");
        }
        copy
    } else {
        store.transfer_item(source_board.id, target.id, &args.key, false)?
    };

    if !args.copy {
        let herdr = Herdr::new();
        let mode = ctx.config.workspace_mode_for(&source_board.slug);
        warn_left_open(&release_items(
            &herdr,
            &store,
            &source_board,
            &[source_item],
            ctx.config,
        ));
        refresh_workspace_summary(&herdr, &store, &source_board, mode);
        start_queue::go_on(&mut store, &source_board, ctx.config, args.json);
    }

    if args.json {
        println!(
            "{}",
            serde_json::to_string_pretty(&serde_json::json!({
                "copy": args.copy,
                "source_board": source_board.slug,
                "target_board": target.slug,
                "item": ShownItem(&target_item),
            }))?
        );
    } else if args.copy {
        println!(
            "copied {} to board {} as {}",
            args.key, target.slug, target_item.key
        );
    } else {
        println!(
            "moved {} to board {} as {}",
            args.key, target.slug, target_item.key
        );
    }
    Ok(())
}

fn rank(args: ItemRankArgs, ctx: Ctx<'_>) -> anyhow::Result<()> {
    let target = match (args.after, args.top) {
        (Some(after), false) => ReorderTarget::After(after),
        (None, true) => ReorderTarget::Top,
        (None, false) => return Err(anyhow!("pass --after KEY or --top")),
        (Some(_), true) => unreachable!("--after conflicts with --top"),
    };

    let mut store = Store::open_default().context("open scrum database")?;
    let board = resolve_board(&mut store, ctx)?.board;
    let item = store.reorder_item(board.id, &args.key, target)?;

    if args.json {
        println!("{}", serde_json::to_string_pretty(&ShownItem(&item))?);
    } else {
        println!("{} ranked (rank {})", item.key, item.rank);
    }
    Ok(())
}

fn archive(args: ItemArchiveArgs, ctx: Ctx<'_>, archive: bool) -> anyhow::Result<()> {
    let mut store = Store::open_default().context("open scrum database")?;
    let board = resolve_board(&mut store, ctx)?.board;
    let before = archive
        .then(|| store.get_item(board.id, &args.key))
        .transpose()?
        .flatten();
    let herdr = Herdr::new();
    let action = if archive {
        ArchiveAction::Archive
    } else {
        ArchiveAction::Restore
    };
    let outcome = archive_items(
        &herdr,
        &mut store,
        &board,
        slice::from_ref(&args.key),
        action,
        ctx.config,
    );
    let result = outcome
        .results
        .into_iter()
        .next()
        .expect("one result for one key");
    let item = match result {
        ArchiveResult::Archived { item, unlink_error } => {
            if let Some(before) = before.filter(|item| item.archived_at.is_none())
                && before.status.is_in_flight()
            {
                eprintln!(
                    "warning: {} was {}; archiving removes it from sprint stats",
                    before.key,
                    before.column().as_str()
                );
            }
            if let Some(error) = unlink_error {
                eprintln!(
                    "warning: {} archived, but clearing its link failed: {error}",
                    item.key
                );
            }
            item
        }
        ArchiveResult::Restored { item, .. } => item,
        ArchiveResult::Failed { error, .. } => return Err(error.into()),
    };

    if archive {
        // Archive behaves like returning work to the backlog: release the
        // managed tab/badges so an agent does not keep running unnoticed.
        warn_left_open(&outcome.left_open);
        start_queue::go_on(&mut store, &board, ctx.config, args.json);
    }

    if args.json {
        println!("{}", serde_json::to_string_pretty(&ShownItem(&item))?);
    } else if archive {
        println!("{} archived", item.key);
    } else {
        println!("{} unarchived", item.key);
    }
    Ok(())
}

fn depend(args: ItemDependArgs, ctx: Ctx<'_>, add: bool) -> anyhow::Result<()> {
    let mut store = Store::open_default().context("open scrum database")?;
    let board = resolve_board(&mut store, ctx)?.board;

    if add {
        store.add_dependency(board.id, &args.key, &args.on)?;
    } else {
        store.remove_dependency(board.id, &args.key, &args.on)?;
        start_queue::go_on(&mut store, &board, ctx.config, args.json);
    }

    if args.json {
        println!(
            "{}",
            serde_json::to_string_pretty(&serde_json::json!({
                "key": args.key,
                "depends_on": args.on,
                "added": add,
            }))?
        );
    } else if add {
        println!("{} now depends on {}", args.key, args.on);
    } else {
        println!("{} no longer depends on {}", args.key, args.on);
    }
    Ok(())
}

fn unblock(args: ItemUnblockArgs, ctx: Ctx<'_>) -> anyhow::Result<()> {
    let mut store = Store::open_default().context("open scrum database")?;
    let (board, config) = resolve_board_of(&mut store, ctx, &args.key)?;
    let config = config.as_ref();
    let outcome = unblock_item(
        &mut store,
        &board,
        config,
        &args.key,
        args.note.as_deref(),
        own_pane_id().as_deref(),
    )?;
    for warning in &outcome.warnings {
        eprintln!("warning: {warning}");
    }
    let item = &outcome.items[0];

    if args.json {
        println!("{}", serde_json::to_string_pretty(&ShownItem(item))?);
    } else {
        match &args.note {
            Some(note) => println!("{} unblocked: {note}", item.key),
            None => println!("{} unblocked", item.key),
        }
    }

    Ok(())
}

fn steps(args: ItemStepsArgs, ctx: Ctx<'_>) -> anyhow::Result<()> {
    let mut store = Store::open_default().context("open scrum database")?;
    let (board, config) = resolve_board_of(&mut store, ctx, &args.key)?;
    let caller = own_pane_id();
    let item = report_steps(
        &mut store,
        &board,
        config.as_ref(),
        &args.key,
        args.steps,
        caller.as_deref(),
    )?;

    if args.json {
        let reported = serde_json::json!({ "key": item.key, "steps": args.steps });
        println!("{}", serde_json::to_string_pretty(&reported)?);
    } else {
        println!("{} steps: {}", item.key, args.steps);
    }

    Ok(())
}

/// A template and its value, as the domain describes the details of a round.
fn in_brackets(detail: Option<(&'static str, String)>) -> String {
    detail
        .map(|(template, value)| format!(" ({})", template.replace("{}", &value)))
        .unwrap_or_default()
}

/// Which agent of the item `key` waits, for how long, and what follows from the answer.
fn standing(wait: &AgentWait, key: &str) -> String {
    let agent = wait.agent.as_deref().unwrap_or("-");
    let who = wait.role.waiting().replace("{}", agent);
    let there = wait.machine.as_ref().map(|name| format!(" on {name}"));
    let since = wait.since.parse::<Timestamp>().ok();
    let lasted = since.map(|since| Timestamp::now().duration_since(since));
    let lasted = lasted.filter(|lasted| lasted.as_mins() > 0);
    let lasted = lasted.map(|lasted| format!(" for {}", format_lasted(lasted)));
    format!(
        "{who}{}{}; answer it in Herdr (`item focus {key}`), and the item is in Review again",
        there.unwrap_or_default(),
        lasted.unwrap_or_default()
    )
}

fn print_item(item: &Item) {
    let goal = if item.goal_item { " · ◎ goal" } else { "" };
    let machine = item.machine.as_deref();
    let machine = machine.map(|name| format!(" · ▣ {name}"));
    let difficulty = item.difficulty.map(|difficulty| format!(" · {difficulty}"));
    println!(
        "{} [{}] {} · {} · {}{}{goal}{}",
        item.key,
        item.kind.as_str(),
        item.column().label(),
        item.priority_label(),
        item.points_label(),
        difficulty.unwrap_or_default(),
        machine.unwrap_or_default()
    );
    println!("  {}", item.title);
}

fn print_event(event: &ItemEvent, key: &str, config: &Config) {
    let transition = match (event.from_status, event.to_status) {
        (Some(from), Some(to)) => format!("{from} -> {to}"),
        (None, Some(to)) => format!("-> {to}"),
        (Some(from), None) => format!("{from} ->"),
        (None, None) => String::new(),
    };
    let from = event.from_machine.as_deref();
    let from = from.map(|machine| format!("from {}", config.display_name(machine)));
    let mut what = [transition, from.unwrap_or_default()].to_vec();
    what.retain(|text| !text.is_empty());
    println!("    {}  {:<14} {}", event.at, event.kind, what.join(", "));
    let note = event
        .note
        .as_deref()
        .map(|note| waiting_commands_in(note, key));
    for line in note.iter().flat_map(|note| note.lines()) {
        println!("      {line}");
    }
}
