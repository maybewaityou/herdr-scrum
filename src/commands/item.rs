use anyhow::{Context, anyhow};
use jiff::ZonedDateTime;

use crate::cli::{
    ItemArchiveArgs, ItemArgs, ItemBlockArgs, ItemCommand, ItemDependArgs, ItemEditArgs,
    ItemLinkArgs, ItemListArgs, ItemMoveArgs, ItemNewArgs, ItemPromptArgs, ItemRankArgs,
    ItemShowArgs, ItemStartArgs, ItemTransferArgs, ItemUnblockArgs, ItemUnlinkArgs, SprintArg,
};
use crate::commands::context::resolve_board;
use crate::config::Config;
use crate::domain::{Board, Item, ItemEvent, ItemKind, NewItem, Status};
use crate::herdr::{Herdr, PluginContext};
use crate::service::{
    FinalizeOptions, StartOptions, clear_item_badges, edit_item_interactive, prompt_item,
    refresh_after_link_change, refresh_item_badges, refresh_workspace_summary, release_managed_tab,
    request_finalize, start_item, uncommitted_review_warning,
};
use crate::store::{ItemEdit, ItemFilter, ReorderTarget, Store};

pub fn run(args: ItemArgs, board_arg: Option<&str>) -> anyhow::Result<()> {
    match args.command {
        ItemCommand::New(args) => new_item(args, board_arg),
        ItemCommand::List(args) => list_items(args, board_arg),
        ItemCommand::Show(args) => show_item(args, board_arg),
        ItemCommand::Move(args) => move_item(args, board_arg),
        ItemCommand::Start(args) => start(args, board_arg),
        ItemCommand::Review(args) => crate::commands::review::run(args, board_arg),
        ItemCommand::Finalize(args) => crate::commands::finalize::run(args, board_arg),
        ItemCommand::Prompt(args) => prompt(args, board_arg),
        ItemCommand::Link(args) => link(args, board_arg),
        ItemCommand::Unlink(args) => unlink(args, board_arg),
        ItemCommand::Edit(args) => edit(args, board_arg),
        ItemCommand::Block(args) => block(args, board_arg),
        ItemCommand::Unblock(args) => unblock(args, board_arg),
        ItemCommand::Depend(args) => depend(args, board_arg, true),
        ItemCommand::Undepend(args) => depend(args, board_arg, false),
        ItemCommand::Archive(args) => archive(args, board_arg, true),
        ItemCommand::Unarchive(args) => archive(args, board_arg, false),
        ItemCommand::Rank(args) => rank(args, board_arg),
        ItemCommand::Transfer(args) => transfer(args, board_arg),
    }
}

fn new_item(args: ItemNewArgs, board_arg: Option<&str>) -> anyhow::Result<()> {
    let mut store = Store::open_default().context("open scrum database")?;
    let board = resolve_board(&mut store, board_arg)?.board;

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
        labels: args.labels,
        external_ref: args.external_ref,
        workspace_id,
        pane_id,
        tab_id: context.as_ref().and_then(|context| context.tab_id.clone()),
        agent_name,
        due_on: args.due,
        estimate_minutes: args.estimate,
        spent_minutes: args.spent,
    };

    let mut item = store.create_item(board.id, &new, sprint_id)?;
    if let Some(parent) = args.parent.as_deref() {
        item = store.set_parent(board.id, &item.key, Some(parent))?;
    }

    if args.json {
        println!("{}", serde_json::to_string_pretty(&item)?);
    } else {
        print_item(&item);
    }

    Ok(())
}

fn list_items(args: ItemListArgs, board_arg: Option<&str>) -> anyhow::Result<()> {
    let mut store = Store::open_default().context("open scrum database")?;
    let board = resolve_board(&mut store, board_arg)?.board;
    let mut items = if args.ready {
        store.list_ready_items(board.id)?
    } else {
        let filter = ItemFilter {
            status: args.status.map(Into::into),
            sprint: args.sprint.into(),
            include_archived: args.include_archived,
        };
        store.list_items(board.id, filter)?
    };

    if let Some(kind) = args.kind {
        let kind: ItemKind = kind.into();
        items.retain(|item| item.kind == kind);
    }
    if let Some(priority) = args.priority {
        items.retain(|item| item.priority == priority);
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
            item.due_on
                .as_deref()
                .is_some_and(|due| due < today.as_str())
        });
    }
    if let Some(limit) = args.limit {
        items.truncate(limit);
    }

    if args.json {
        println!("{}", serde_json::to_string_pretty(&items)?);
        return Ok(());
    }

    if items.is_empty() {
        println!("no items");
        return Ok(());
    }

    println!(
        "{:<6} {:<8} {:<12} {:<4} {:<6} TITLE",
        "KEY", "KIND", "STATUS", "PRI", "PTS"
    );
    for item in items {
        println!(
            "{:<6} {:<8} {:<12} {:<4} {:<6} {}",
            item.key,
            item.kind.as_str(),
            item.status.label(),
            item.priority_label(),
            item.points_label(),
            item.title
        );
    }

    Ok(())
}

fn show_item(args: ItemShowArgs, board_arg: Option<&str>) -> anyhow::Result<()> {
    let mut store = Store::open_default().context("open scrum database")?;
    let board = resolve_board(&mut store, board_arg)?.board;
    let item = store
        .get_item(board.id, &args.key)?
        .ok_or_else(|| anyhow!("item not found: {}", args.key))?;
    let events = store.events_for_item(item.id)?;
    let (blocked_by, blocks) = store.dependencies_for_item(board.id, &args.key)?;
    let (parent, children) = store.hierarchy_for_item(board.id, &args.key)?;

    if args.json {
        let payload = serde_json::json!({
            "item": item,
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
        println!("{}", serde_json::to_string_pretty(&payload)?);
        return Ok(());
    }

    print_item(&item);
    if let Some(description) = &item.description {
        println!("  description: {description}");
    }
    if let Some(acceptance) = &item.acceptance {
        println!("  acceptance:  {acceptance}");
    }
    if !item.labels.is_empty() {
        println!("  labels:      {}", item.labels.join(", "));
    }
    if let Some(agent) = &item.agent_name {
        println!("  agent:       {agent}");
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

    println!("  events:");
    if events.is_empty() {
        println!("    (none)");
    } else {
        for event in events {
            print_event(&event);
        }
    }

    Ok(())
}

fn move_item(args: ItemMoveArgs, board_arg: Option<&str>) -> anyhow::Result<()> {
    let mut store = Store::open_default().context("open scrum database")?;
    let board = resolve_board(&mut store, board_arg)?.board;

    match (&args.key, args.status, args.to) {
        (Some(key), Some(status), None) if args.keys.is_empty() => {
            let target: Status = status.into();
            let existing = store
                .get_item(board.id, key)?
                .ok_or_else(|| anyhow!("item not found: {key}"))?;
            guard_move(&store, board.id, key, target, args.force)?;
            if maybe_start_finalize(&mut store, &board, &existing, target, args.force, args.json)? {
                return Ok(());
            }
            let item = store.move_item(board.id, key, target)?;
            refresh_move(&store, &board, &existing, &item);
            warn_wip(&store, board.id, target);
            warn_uncommitted(&board, &existing, target);

            if args.json {
                println!("{}", serde_json::to_string_pretty(&item)?);
            } else {
                println!("{} moved to {}", item.key, item.status.label());
            }
        }
        (None, None, Some(to)) if !args.keys.is_empty() => {
            let target: Status = to.into();
            if target == Status::Done && !args.force && Config::load().finalize.agent().is_some() {
                return Err(anyhow!(
                    "bulk Done is disabled while [finalize] is enabled; move Review items one at \
                     a time, or pass --force to skip the merge/cleanup gate"
                ));
            }
            let mut keys: Vec<String> = Vec::new();
            for key in &args.keys {
                if !keys.iter().any(|seen| seen == key) {
                    keys.push(key.clone());
                }
            }

            let mut existing = Vec::with_capacity(keys.len());
            for key in &keys {
                let item = store
                    .get_item(board.id, key)?
                    .ok_or_else(|| anyhow!("item not found: {key}"))?;
                guard_move(&store, board.id, key, target, args.force)?;
                existing.push(item);
            }

            let moved = store.move_items(board.id, &keys, target)?;
            let herdr = Herdr::new();
            for item in &moved {
                match existing.iter().find(|before| before.key == item.key) {
                    Some(before) => {
                        refresh_after_link_change(&herdr, &store, before, item);
                        if before.tab_id != item.tab_id {
                            release_managed_tab(&herdr, &store, before);
                        }
                    }
                    None => refresh_item_badges(&herdr, &store, item),
                }
            }
            refresh_workspace_summary(&herdr, &store, &board);
            warn_wip(&store, board.id, target);
            for before in &existing {
                warn_uncommitted(&board, before, target);
            }

            if args.json {
                println!("{}", serde_json::to_string_pretty(&moved)?);
            } else {
                for item in moved {
                    println!("{} moved to {}", item.key, item.status.label());
                }
            }
        }
        _ => {
            return Err(anyhow!(
                "use `item move KEY STATUS` or `item move --to STATUS --key KEY ...`"
            ));
        }
    }

    Ok(())
}

fn warn_wip(store: &Store, board_id: i64, status: Status) {
    let limits = Config::load().wip_limits;
    let Some(limit) = limits.limit_for(status) else {
        return;
    };
    match store.count_items_in_status(board_id, status) {
        Ok(count) if count > limit => eprintln!(
            "warning: {} has {count} item(s); the WIP limit is {limit}",
            status.label()
        ),
        _ => {}
    }
}

/// Warn when a worktree item enters Review with uncommitted changes. The move
/// still succeeds; the warning explains that Review/finalize only see commits.
fn warn_uncommitted(board: &Board, item: &Item, target: Status) {
    let mode = Config::load().workspace_mode();
    if let Some(warning) = uncommitted_review_warning(board, item, target, mode) {
        eprintln!("warning: {warning}");
    }
}

/// Intercept Review -> Done and start the configured finalizer instead.
///
/// Returns true when a finalizer was started (the item stays in Review).
fn maybe_start_finalize(
    store: &mut Store,
    board: &crate::domain::Board,
    item: &Item,
    target: Status,
    force: bool,
    json: bool,
) -> anyhow::Result<bool> {
    if target != Status::Done || force || item.status != Status::Review {
        return Ok(false);
    }
    let config = Config::load();
    let Some(agent_kind) = config.finalize.agent() else {
        return Ok(false);
    };
    let agent_kind = agent_kind.to_string();
    let agent_args = config.agent_args_for(&agent_kind);
    let outcome = request_finalize(
        store,
        board,
        item,
        &config.finalize,
        &FinalizeOptions {
            agent_kind,
            agent_args,
            dry_run: false,
            language: config.agent_language(),
        },
    )?;
    let Some(outcome) = outcome else {
        return Ok(false);
    };

    if json {
        println!("{}", serde_json::to_string_pretty(item)?);
        eprintln!(
            "finalize started for {} as {}",
            item.key, outcome.agent_name
        );
    } else {
        println!(
            "finalize started for {} as {}",
            item.key, outcome.agent_name
        );
        println!("the item stays in Review until `item finalize finish` succeeds");
        if let Some(branch) = &outcome.branch {
            println!("branch:    {branch}");
        }
        if let Some(path) = &outcome.worktree_path {
            println!("worktree:  {path}");
        }
    }
    Ok(true)
}

fn guard_move(
    store: &Store,
    board_id: i64,
    key: &str,
    target: Status,
    force: bool,
) -> anyhow::Result<()> {
    if target == Status::InProgress && !force {
        let blockers = store.open_blockers(board_id, key)?;
        if !blockers.is_empty() {
            return Err(anyhow!(
                "{} is blocked by {}; finish those first or pass --force",
                key,
                blockers
                    .iter()
                    .map(|item| item.key.as_str())
                    .collect::<Vec<_>>()
                    .join(", ")
            ));
        }
    }
    Ok(())
}

fn refresh_move(store: &Store, board: &crate::domain::Board, existing: &Item, item: &Item) {
    let herdr = Herdr::new();
    refresh_after_link_change(&herdr, store, existing, item);
    if existing.tab_id != item.tab_id {
        release_managed_tab(&herdr, store, existing);
    }
    refresh_workspace_summary(&herdr, store, board);
}

fn start(args: ItemStartArgs, board_arg: Option<&str>) -> anyhow::Result<()> {
    let mut store = Store::open_default().context("open scrum database")?;
    let board = resolve_board(&mut store, board_arg)?.board;
    let item = store
        .get_item(board.id, &args.key)?
        .ok_or_else(|| anyhow!("item not found: {}", args.key))?;
    let config = Config::load();
    let prompt_template = config
        .start_prompt_template()
        .context("load start prompt template")?;
    let agent_kind = args
        .agent
        .or(config.default_agent_kind.clone())
        .unwrap_or_else(|| "claude".to_string());
    let workspace_mode = config.workspace_mode();
    let agent_args = if args.agent_args.is_empty() {
        config.agent_args_for(&agent_kind)
    } else {
        args.agent_args.clone()
    };

    let outcome = start_item(
        &mut store,
        &board,
        &item,
        &StartOptions {
            agent_kind,
            agent_args,
            dry_run: args.dry_run,
            workspace_mode,
            prompt_template,
            language: config.agent_language(),
        },
    )?;

    if args.json {
        println!("{}", serde_json::to_string_pretty(&outcome)?);
        return Ok(());
    }

    if outcome.dry_run {
        println!("dry run for {} (no changes)", outcome.key);
        println!("agent: {}", outcome.agent_name);
        if !outcome.agent_args.is_empty() {
            println!("agent args: {}", outcome.agent_args.join(" "));
        }
        println!("mode: {}", outcome.workspace_mode);
        if let Some(warning) = &outcome.warning {
            println!("warning: {warning}");
        }
        if let Some(branch) = &outcome.branch {
            println!("branch: {branch}");
        }
        println!("workspace label: {}", outcome.workspace_label);
        println!("tab label:       {}", outcome.tab_label);
        println!("prompt:\n{}", outcome.prompt);
        return Ok(());
    }

    println!("started {} as {}", outcome.key, outcome.agent_name);
    if !outcome.agent_args.is_empty() {
        println!("agent args: {}", outcome.agent_args.join(" "));
    }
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
    if let Some(error) = &outcome.prompt_error {
        println!("warning: prompt was not delivered: {error}");
    }

    Ok(())
}

fn prompt(args: ItemPromptArgs, board_arg: Option<&str>) -> anyhow::Result<()> {
    let message = match (args.message, args.from_file) {
        (Some(_), Some(_)) => {
            return Err(anyhow!("provide either MESSAGE or --from-file, not both"));
        }
        (Some(message), None) => message,
        (None, Some(path)) => read_prompt_file(&path)?,
        (None, None) => return Err(anyhow!("provide MESSAGE or --from-file")),
    };

    let mut store = Store::open_default().context("open scrum database")?;
    let board = resolve_board(&mut store, board_arg)?.board;
    let outcome = prompt_item(&mut store, &board, &args.key, &message, args.capture)?;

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

fn read_prompt_file(path: &str) -> anyhow::Result<String> {
    if path == "-" {
        std::io::read_to_string(std::io::stdin()).context("read prompt from stdin")
    } else {
        std::fs::read_to_string(path).with_context(|| format!("read {path}"))
    }
}

fn link(args: ItemLinkArgs, board_arg: Option<&str>) -> anyhow::Result<()> {
    if args.workspace.is_none() && args.pane.is_none() && args.tab.is_none() && args.agent.is_none()
    {
        return Err(anyhow!(
            "provide at least one of --workspace, --pane, --tab or --agent"
        ));
    }

    let mut store = Store::open_default().context("open scrum database")?;
    let board = resolve_board(&mut store, board_arg)?.board;
    let item = store.link_item(
        board.id,
        &args.key,
        args.workspace.as_deref(),
        args.pane.as_deref(),
        args.tab.as_deref(),
        args.agent.as_deref(),
    )?;
    refresh_item_badges(&Herdr::new(), &store, &item);

    if args.json {
        println!("{}", serde_json::to_string_pretty(&item)?);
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

fn unlink(args: ItemUnlinkArgs, board_arg: Option<&str>) -> anyhow::Result<()> {
    let mut store = Store::open_default().context("open scrum database")?;
    let board = resolve_board(&mut store, board_arg)?.board;
    let existing = store
        .get_item(board.id, &args.key)?
        .ok_or_else(|| anyhow!("item not found: {}", args.key))?;
    let herdr = Herdr::new();
    clear_item_badges(&herdr, &store, &existing);

    let item = store.unlink_item(board.id, &args.key)?;
    release_managed_tab(&herdr, &store, &existing);
    refresh_workspace_summary(&herdr, &store, &board);

    if args.json {
        println!("{}", serde_json::to_string_pretty(&item)?);
    } else {
        println!("{} unlinked", item.key);
    }

    Ok(())
}

fn edit(args: ItemEditArgs, board_arg: Option<&str>) -> anyhow::Result<()> {
    let mut store = Store::open_default().context("open scrum database")?;
    let board = resolve_board(&mut store, board_arg)?.board;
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
        || args.clear_spent;
    let has_parent_flags = args.parent.is_some() || args.clear_parent;
    let parent = if args.clear_parent {
        None
    } else {
        args.parent.as_deref()
    };

    let updated = if has_field_flags {
        let points = if args.clear_points {
            None
        } else {
            args.points.or(item.points)
        };
        let description = if args.clear_desc {
            None
        } else {
            args.desc.or(item.description)
        };
        let acceptance = if args.clear_accept {
            None
        } else {
            args.accept.or(item.acceptance)
        };
        let labels = if args.clear_labels {
            Vec::new()
        } else if args.labels.is_empty() {
            item.labels
        } else {
            args.labels
        };
        let external_ref = if args.clear_external_ref {
            None
        } else {
            args.external_ref
                .clone()
                .or_else(|| item.external_ref.clone())
        };
        let due_on = if args.clear_due {
            Some(None)
        } else {
            args.due.map(Some)
        };
        let estimate_minutes = if args.clear_estimate {
            Some(None)
        } else {
            args.estimate.map(Some)
        };
        let spent_minutes = if args.clear_spent {
            Some(None)
        } else {
            args.spent.map(Some)
        };
        let edit = ItemEdit {
            title: args.title.unwrap_or(item.title),
            kind: args.kind.map(Into::into).unwrap_or(item.kind),
            priority: args.priority.unwrap_or(item.priority),
            points,
            description,
            acceptance,
            labels,
            external_ref,
            due_on,
            estimate_minutes,
            spent_minutes,
        };
        let updated = store.update_item(board.id, &args.key, &edit)?;
        if has_parent_flags {
            store.set_parent(board.id, &updated.key, parent)?
        } else {
            updated
        }
    } else if has_parent_flags {
        store.set_parent(board.id, &item.key, parent)?
    } else {
        edit_item_interactive(&mut store, &board, &args.key)?
    };

    refresh_item_badges(&Herdr::new(), &store, &updated);

    if args.json {
        println!("{}", serde_json::to_string_pretty(&updated)?);
    } else {
        print_item(&updated);
    }

    Ok(())
}

fn block(args: ItemBlockArgs, board_arg: Option<&str>) -> anyhow::Result<()> {
    let mut store = Store::open_default().context("open scrum database")?;
    let board = resolve_board(&mut store, board_arg)?.board;
    let item = store.block_item(board.id, &args.key, args.reason.as_deref())?;
    let herdr = Herdr::new();
    refresh_item_badges(&herdr, &store, &item);
    refresh_workspace_summary(&herdr, &store, &board);

    if args.json {
        println!("{}", serde_json::to_string_pretty(&item)?);
    } else {
        match &args.reason {
            Some(reason) => println!("{} blocked: {reason}", item.key),
            None => println!("{} blocked", item.key),
        }
    }

    Ok(())
}

fn transfer(args: ItemTransferArgs, board_arg: Option<&str>) -> anyhow::Result<()> {
    let mut store = Store::open_default().context("open scrum database")?;
    let source_board = resolve_board(&mut store, board_arg)?.board;
    let target = store
        .board_by_slug_or_id(&args.to_board)?
        .ok_or_else(|| anyhow!("board not found: {}", args.to_board))?;
    let source_item = store
        .get_item(source_board.id, &args.key)?
        .ok_or_else(|| anyhow!("item not found: {}", args.key))?;

    let target_item = store.transfer_item(source_board.id, target.id, &args.key, args.copy)?;

    if !args.copy {
        let herdr = Herdr::new();
        clear_item_badges(&herdr, &store, &source_item);
        release_managed_tab(&herdr, &store, &source_item);
        refresh_workspace_summary(&herdr, &store, &source_board);
    }

    if args.json {
        println!(
            "{}",
            serde_json::to_string_pretty(&serde_json::json!({
                "copy": args.copy,
                "source_board": source_board.slug,
                "target_board": target.slug,
                "item": target_item,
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

fn rank(args: ItemRankArgs, board_arg: Option<&str>) -> anyhow::Result<()> {
    let target = match (args.after, args.top) {
        (Some(after), false) => ReorderTarget::After(after),
        (None, true) => ReorderTarget::Top,
        (None, false) => return Err(anyhow!("pass --after KEY or --top")),
        (Some(_), true) => unreachable!("--after conflicts with --top"),
    };

    let mut store = Store::open_default().context("open scrum database")?;
    let board = resolve_board(&mut store, board_arg)?.board;
    let item = store.reorder_item(board.id, &args.key, target)?;

    if args.json {
        println!("{}", serde_json::to_string_pretty(&item)?);
    } else {
        println!("{} ranked (rank {})", item.key, item.rank);
    }
    Ok(())
}

fn archive(args: ItemArchiveArgs, board_arg: Option<&str>, archive: bool) -> anyhow::Result<()> {
    let mut store = Store::open_default().context("open scrum database")?;
    let board = resolve_board(&mut store, board_arg)?.board;
    let mut item = if archive {
        let before = store.get_item(board.id, &args.key)?;
        let item = store.archive_item(board.id, &args.key)?;
        if let Some(before) = before.filter(|item| item.archived_at.is_none())
            && before.status.is_in_flight()
        {
            eprintln!(
                "warning: {} was {}; archiving removes it from sprint stats",
                before.key,
                before.status.as_str()
            );
        }
        item
    } else {
        store.unarchive_item(board.id, &args.key)?
    };

    if archive {
        // Archive behaves like returning work to the backlog: release the
        // managed tab/badges so an agent does not keep running unnoticed.
        let herdr = Herdr::new();
        clear_item_badges(&herdr, &store, &item);
        release_managed_tab(&herdr, &store, &item);
        if item.workspace_id.is_some()
            || item.tab_id.is_some()
            || item.pane_id.is_some()
            || item.agent_name.is_some()
        {
            item = store.unlink_item(board.id, &item.key)?;
        }
        refresh_workspace_summary(&herdr, &store, &board);
    }

    if args.json {
        println!("{}", serde_json::to_string_pretty(&item)?);
    } else if archive {
        println!("{} archived", item.key);
    } else {
        println!("{} unarchived", item.key);
    }
    Ok(())
}

fn depend(args: ItemDependArgs, board_arg: Option<&str>, add: bool) -> anyhow::Result<()> {
    let mut store = Store::open_default().context("open scrum database")?;
    let board = resolve_board(&mut store, board_arg)?.board;

    if add {
        store.add_dependency(board.id, &args.key, &args.on)?;
    } else {
        store.remove_dependency(board.id, &args.key, &args.on)?;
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

fn unblock(args: ItemUnblockArgs, board_arg: Option<&str>) -> anyhow::Result<()> {
    let mut store = Store::open_default().context("open scrum database")?;
    let board = resolve_board(&mut store, board_arg)?.board;
    let item = store.unblock_item(board.id, &args.key, args.note.as_deref())?;
    let herdr = Herdr::new();
    refresh_item_badges(&herdr, &store, &item);
    refresh_workspace_summary(&herdr, &store, &board);

    if args.json {
        println!("{}", serde_json::to_string_pretty(&item)?);
    } else {
        match &args.note {
            Some(note) => println!("{} unblocked: {note}", item.key),
            None => println!("{} unblocked", item.key),
        }
    }

    Ok(())
}

fn print_item(item: &Item) {
    println!(
        "{} [{}] {} · {} · {}",
        item.key,
        item.kind.as_str(),
        item.status.label(),
        item.priority_label(),
        item.points_label()
    );
    println!("  {}", item.title);
}

fn print_event(event: &ItemEvent) {
    let transition = match (event.from_status, event.to_status) {
        (Some(from), Some(to)) => format!("{from} -> {to}"),
        (None, Some(to)) => format!("-> {to}"),
        (Some(from), None) => format!("{from} ->"),
        (None, None) => String::new(),
    };
    println!("    {}  {:<14} {}", event.at, event.kind, transition);
    if let Some(note) = &event.note {
        println!("      {note}");
    }
}
