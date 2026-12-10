use anyhow::{Context, anyhow};

use crate::cli::{
    ItemArchiveArgs, ItemArgs, ItemBlockArgs, ItemCommand, ItemDependArgs, ItemEditArgs,
    ItemLinkArgs, ItemListArgs, ItemMoveArgs, ItemNewArgs, ItemPromptArgs, ItemShowArgs,
    ItemStartArgs, ItemUnblockArgs, ItemUnlinkArgs, SprintArg,
};
use crate::commands::context::resolve_board;
use crate::config::Config;
use crate::domain::{Item, ItemEvent, NewItem, Status};
use crate::herdr::{Herdr, PluginContext};
use crate::service::{
    StartOptions, clear_item_badges, edit_item_interactive, prompt_item, refresh_after_link_change,
    refresh_item_badges, refresh_workspace_summary, release_managed_tab, start_item,
};
use crate::store::{ItemEdit, ItemFilter, Store};

pub fn run(args: ItemArgs, board_arg: Option<&str>) -> anyhow::Result<()> {
    match args.command {
        ItemCommand::New(args) => new_item(args, board_arg),
        ItemCommand::List(args) => list_items(args, board_arg),
        ItemCommand::Show(args) => show_item(args, board_arg),
        ItemCommand::Move(args) => move_item(args, board_arg),
        ItemCommand::Start(args) => start(args, board_arg),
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
    };

    let item = store.create_item(board.id, &new, sprint_id)?;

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
    let items = if args.ready {
        store.list_ready_items(board.id)?
    } else {
        let filter = ItemFilter {
            status: args.status.map(Into::into),
            sprint: args.sprint.into(),
            include_archived: args.include_archived,
        };
        store.list_items(board.id, filter)?
    };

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

    if args.json {
        let payload = serde_json::json!({
            "item": item,
            "events": events,
            "dependencies": {
                "blocked_by": blocked_by.iter().map(|item| &item.key).collect::<Vec<_>>(),
                "blocks": blocks.iter().map(|item| &item.key).collect::<Vec<_>>(),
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
    let existing = store
        .get_item(board.id, &args.key)?
        .ok_or_else(|| anyhow!("item not found: {}", args.key))?;
    let target: Status = args.status.into();
    if target == Status::InProgress && !args.force {
        let blockers = store.open_blockers(board.id, &args.key)?;
        if !blockers.is_empty() {
            return Err(anyhow!(
                "{} is blocked by {}; finish those first or pass --force",
                args.key,
                blockers
                    .iter()
                    .map(|item| item.key.as_str())
                    .collect::<Vec<_>>()
                    .join(", ")
            ));
        }
    }
    let item = store.move_item(board.id, &args.key, target)?;
    let herdr = Herdr::new();
    refresh_after_link_change(&herdr, &existing, &item);
    if existing.tab_id != item.tab_id {
        release_managed_tab(&herdr, &existing);
    }
    refresh_workspace_summary(&herdr, &store, &board);

    if args.json {
        println!("{}", serde_json::to_string_pretty(&item)?);
    } else {
        println!("{} moved to {}", item.key, item.status.label());
    }

    Ok(())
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
    refresh_item_badges(&Herdr::new(), &item);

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
    clear_item_badges(&herdr, &existing);

    let item = store.unlink_item(board.id, &args.key)?;
    release_managed_tab(&herdr, &existing);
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

    let has_flags = args.title.is_some()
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
        || args.clear_external_ref;

    let updated = if has_flags {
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
        let edit = ItemEdit {
            title: args.title.unwrap_or(item.title),
            kind: args.kind.map(Into::into).unwrap_or(item.kind),
            priority: args.priority.unwrap_or(item.priority),
            points,
            description,
            acceptance,
            labels,
            external_ref,
        };
        store.update_item(board.id, &args.key, &edit)?
    } else {
        edit_item_interactive(&mut store, &board, &args.key)?
    };

    refresh_item_badges(&Herdr::new(), &updated);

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
    refresh_item_badges(&herdr, &item);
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

fn archive(args: ItemArchiveArgs, board_arg: Option<&str>, archive: bool) -> anyhow::Result<()> {
    let mut store = Store::open_default().context("open scrum database")?;
    let board = resolve_board(&mut store, board_arg)?.board;
    let mut item = if archive {
        store.archive_item(board.id, &args.key)?
    } else {
        store.unarchive_item(board.id, &args.key)?
    };

    if archive {
        // Archive behaves like returning work to the backlog: release the
        // managed tab/badges so an agent does not keep running unnoticed.
        let herdr = Herdr::new();
        clear_item_badges(&herdr, &item);
        release_managed_tab(&herdr, &item);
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
    refresh_item_badges(&herdr, &item);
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
