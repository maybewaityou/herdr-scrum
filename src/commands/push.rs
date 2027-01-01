//! `push`: showing what is merged but not on the remote yet, and pushing that after one
//! confirmation.

use std::io::{IsTerminal, Write};

use anyhow::{Context, bail};
use serde::Serialize;

use super::context::{Ctx, open_board};
use crate::cli::PushArgs;
use crate::domain::{Board, Status, short_commit};
use crate::herdr::own_pane_id;
use crate::output;
use crate::service::push::{PushPlan, plan_push, push};
use crate::service::push_apart;
use crate::service::unpushed::Unpushed;

pub fn run(args: PushArgs, ctx: Ctx<'_>) -> anyhow::Result<()> {
    let (mut store, board) = open_board(ctx, args.dry_run)?;
    if args.confirmed {
        return push_apart::run(&mut store, &board, own_pane_id().as_deref());
    }
    let plan = plan_push(&store, ctx.config, &board)?;
    let has_news = plan.unpushed.commits > 0;
    if !args.json {
        print!("{}", describe(&board, &plan));
    }
    if args.dry_run || !has_news {
        return print_json(args.json, &board, &plan, None);
    }
    if !args.yes {
        // stdout is only for the result then.
        if args.json {
            eprint!("{}", describe(&board, &plan));
        }
        confirm(&plan)?;
    }

    let pushed = push(
        &mut store,
        &board,
        &plan,
        own_pane_id().as_deref(),
        // What Git and the hook write is not the result either.
        &mut |text| eprint!("{text}"),
    )?;
    if !args.json {
        println!(
            "pushed {} to {}, which is at {} now",
            commits(plan.unpushed.commits),
            plan.place(),
            short_commit(&plan.commit)
        );
        if pushed.left.commits > 0 {
            println!(
                "not pushed: {}, merged into {} meanwhile; `herdr-scrum push` shows them",
                with_items(&pushed.left),
                plan.branch
            );
        }
    }
    for warning in &pushed.warnings {
        eprintln!("warning: {warning}");
    }
    print_json(args.json, &board, &plan, Some(&pushed.left))
}

/// What the human confirms: what goes where.
fn describe(board: &Board, plan: &PushPlan) -> String {
    let PushPlan {
        branch,
        remote_branch,
        unpushed,
        ..
    } = plan;
    // A remote without a name goes by its address.
    let addresses = plan.addresses.join(", ");
    let address = if addresses == plan.remote {
        String::new()
    } else {
        format!(" ({addresses})")
    };
    let there = match &plan.remote_commit {
        Some(commit) => format!("at {} there", short_commit(commit)),
        None => "which is created there".to_string(),
    };
    let mut text = format!(
        "board: {}\nfrom:  {branch}, at {}\nto:    {remote_branch} on {}{address}, {there}\n",
        board.slug,
        short_commit(&plan.commit),
        plan.remote,
    );
    if let Some(compared) = &plan.compared_with {
        text.push_str(&format!(
            "       compared with {compared} (the first push address)\n"
        ));
    }
    if unpushed.commits == 0 {
        text.push_str("Nothing to push: all commits are there.\n");
        return text;
    }
    let (commits, items) = (commits(unpushed.commits), &unpushed.items);
    if items.is_empty() {
        text.push_str(&format!("\n{commits}, from no item of this board\n"));
        return text;
    }
    text.push_str(&format!(
        "\n{commits}, with the work of {}:\n",
        counted(items.len(), "item")
    ));
    for item in items {
        // Whatever else is in the Base Branch was merged by hand.
        let status = match item.status {
            Status::Done => String::new(),
            status => format!(" ({})", status.label()),
        };
        text.push_str(&format!("  {} {}{status}\n", item.key, item.title));
    }
    text
}

fn confirm(plan: &PushPlan) -> anyhow::Result<()> {
    let stdin = std::io::stdin();
    if !stdin.is_terminal() || !output::stderr().is_terminal() {
        bail!(
            "nothing was pushed: a human has to confirm it. Run `herdr-scrum push` in a terminal, \
             or pass --yes once they have asked for this push"
        );
    }
    let commits = commits(plan.unpushed.commits);
    let question = format!("\nPush {commits} to {}? [y/N] ", plan.place());
    // In one piece: the terminal shows the keys of somebody who types ahead between two.
    eprint!("{question}");
    output::stderr().flush()?;
    let mut answer = String::new();
    stdin.read_line(&mut answer).context("read the answer")?;
    if !matches!(answer.trim(), "y" | "Y" | "yes") {
        bail!("nothing was pushed");
    }
    Ok(())
}

/// The same for scripts. `left` is what was merged meanwhile, if there was a push.
fn print_json(
    wanted: bool,
    board: &Board,
    plan: &PushPlan,
    left: Option<&Unpushed>,
) -> anyhow::Result<()> {
    #[derive(Serialize)]
    struct Shown<'a> {
        board: &'a str,
        #[serde(flatten)]
        plan: &'a PushPlan,
        pushed: bool,
        #[serde(skip_serializing_if = "Option::is_none")]
        left: Option<&'a Unpushed>,
    }
    if wanted {
        let shown = Shown {
            board: &board.slug,
            plan,
            pushed: left.is_some(),
            left,
        };
        println!("{}", serde_json::to_string_pretty(&shown)?);
    }
    Ok(())
}

/// Such as `2 commits (S-3, S-4)`.
fn with_items(unpushed: &Unpushed) -> String {
    let keys: Vec<&str> = unpushed.items.iter().map(|it| it.key.as_str()).collect();
    let commits = commits(unpushed.commits);
    if keys.is_empty() {
        commits
    } else {
        format!("{commits} ({})", keys.join(", "))
    }
}

fn commits(count: usize) -> String {
    counted(count, "commit")
}

fn counted(count: usize, what: &str) -> String {
    let plural = if count == 1 { "" } else { "s" };
    format!("{count} {what}{plural}")
}
