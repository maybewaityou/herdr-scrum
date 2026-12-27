//! The list of Follow-ups, and what the human decides about them.

use anyhow::Context;

use crate::cli::{FollowUpArgs, FollowUpCommand, FollowUpDecideArgs, FollowUpListArgs};
use crate::commands::context::{Ctx, resolve_board};
use crate::domain::{FollowUp, FollowUpState, NewItem, Wording, hanging};
use crate::service::file_follow_up;
use crate::store::{Store, StoreError};

pub fn run(args: FollowUpArgs, ctx: Ctx<'_>) -> anyhow::Result<()> {
    match args.command {
        FollowUpCommand::List(args) => list(args, ctx),
        FollowUpCommand::File(args) => file(args, ctx),
        FollowUpCommand::Dismiss(args) => dismiss(args, ctx),
    }
}

fn list(args: FollowUpListArgs, ctx: Ctx<'_>) -> anyhow::Result<()> {
    let mut store = Store::open_default().context("open scrum database")?;
    let board = resolve_board(&mut store, ctx)?.board;
    let mut follow_ups = match args.item {
        Some(key) => {
            let item = store
                .get_item(board.id, &key)?
                .ok_or(StoreError::ItemNotFound(key))?;
            store.follow_ups_of_item(item.id)?
        }
        None => store.follow_ups(board.id)?,
    };
    if !args.all {
        follow_ups.retain(FollowUp::is_open);
    }
    if args.json {
        println!("{}", serde_json::to_string_pretty(&follow_ups)?);
        return Ok(());
    }
    if follow_ups.is_empty() {
        println!("no {}follow-ups", if args.all { "" } else { "open " });
    }
    for follow_up in &follow_ups {
        print_follow_up(follow_up, 0);
        println!("    on {} {}", follow_up.item, follow_up.item_title);
    }
    Ok(())
}

fn file(args: FollowUpDecideArgs, ctx: Ctx<'_>) -> anyhow::Result<()> {
    let mut store = Store::open_default().context("open scrum database")?;
    let board = resolve_board(&mut store, ctx)?.board;
    let item = file_follow_up(&mut store, &board, args.id)?;
    if args.json {
        println!("{}", serde_json::to_string_pretty(&item)?);
    } else {
        println!("{} added to the Product Backlog: {}", item.key, item.title);
    }
    Ok(())
}

fn dismiss(args: FollowUpDecideArgs, ctx: Ctx<'_>) -> anyhow::Result<()> {
    let mut store = Store::open_default().context("open scrum database")?;
    let board = resolve_board(&mut store, ctx)?.board;
    let follow_up = store.dismiss_follow_up(board.id, args.id)?;
    if args.json {
        println!("{}", serde_json::to_string_pretty(&follow_up)?);
    } else {
        println!(
            "#{} dismissed: {}",
            follow_up.id,
            NewItem::title_of(&follow_up.text)
        );
    }
    Ok(())
}

/// One Follow-up, `indent` columns from the left: what it says, who it is from and what
/// became of it.
pub(super) fn print_follow_up(follow_up: &FollowUp, indent: usize) {
    let id = format!("#{} ", follow_up.id);
    let text = hanging(&follow_up.text, indent + 4);
    println!("{:indent$}{id}{text}", "");
    let author = follow_up.author(Wording::ENGLISH);
    let state = match (&follow_up.filed_as, follow_up.state) {
        (Some(key), _) => format!("filed as {key}"),
        (None, FollowUpState::Dismissed) => "dismissed".to_string(),
        (None, _) => "open".to_string(),
    };
    println!("{:indent$}    {state} · {author}", "");
}

/// Tell an agent that what it left for later has arrived.
pub(super) fn print_recorded(key: &str, follow_ups: &[FollowUp]) {
    let open = follow_ups.iter().filter(|it| it.is_open()).count();
    if open > 0 {
        println!("{key} has {open} open follow-up(s); the human decides what becomes of them");
    }
}
