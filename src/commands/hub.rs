use std::io::{BufRead, IsTerminal, Read, Write};

use anyhow::Context;
use jiff::{SignedDuration, Timestamp};

use super::watch::ago;
use crate::cli::{HubArgs, HubCommand, HubConnectArgs, HubNameArgs, HubStatusArgs};
use crate::domain::facilitator::format_lasted;
use crate::domain::{HubLink, Presence, SharedBoard};
use crate::output;
use crate::service::hub::{self, HubStatus};
use crate::service::watch::BackgroundTimer;
use crate::store::Store;

const NOT_CONNECTED: &str = "not connected (`herdr-scrum hub connect CODE`)";

pub fn run(args: HubArgs) -> anyhow::Result<()> {
    match args.command {
        HubCommand::Connect(args) => connect(args),
        HubCommand::Status(args) => status(args),
        HubCommand::Invite(args) => invite(args),
        HubCommand::Revoke(args) => revoke(args),
        HubCommand::Disconnect => disconnect(),
    }
}

fn open() -> anyhow::Result<Store> {
    Store::open_default().context("open scrum database")
}

fn connect(args: HubConnectArgs) -> anyhow::Result<()> {
    let code = match args.code.as_str() {
        "-" => read_code()?,
        _ => args.code,
    };
    let mut store = open()?;
    let hub::Connection { link, is_stranger } = hub::connect(&mut store, &code)?;
    println!("connected to the hub as {}", link.name);
    print_machines(&link);
    if link.can_invite {
        println!("`herdr-scrum hub invite NAME` makes a connection code for another computer");
    }
    if is_stranger {
        eprintln!(
            "warning: this computer has made a new signing key, which the other machines do not \
             have; run `herdr-scrum hub revoke NAME` for each of them, then invite it again"
        );
    }
    if let Some(warning) = timer_warning() {
        eprintln!("warning: {warning}");
    }
    Ok(())
}

/// The code from the standard input: one line that somebody pastes, or all of a pipe.
fn read_code() -> anyhow::Result<String> {
    let mut stdin = std::io::stdin().lock();
    let mut code = String::new();
    let read = if std::io::stdin().is_terminal() {
        eprint!("connection code: ");
        output::stderr().flush()?;
        stdin.read_line(&mut code)
    } else {
        stdin.read_to_string(&mut code)
    };
    read.context("read the connection code")?;
    Ok(code)
}

/// Without the Background Timer the others take this computer for Offline.
pub(super) fn timer_warning() -> Option<&'static str> {
    (!BackgroundTimer::new().status().works()).then_some(
        "the background timer does not run, so the other machines will see this computer as \
         offline; run `herdr-scrum watch install`",
    )
}

fn status(args: HubStatusArgs) -> anyhow::Result<()> {
    let mut store = Store::open_default_for_reading().context("open scrum database")?;
    let status = hub::status(&mut store)?;
    if args.json {
        let json = status_json(status.as_ref());
        println!("{}", serde_json::to_string_pretty(&json)?);
        return Ok(());
    }
    let Some(status) = status else {
        println!("hub: {NOT_CONNECTED}");
        return Ok(());
    };
    println!("hub: {}", status.url);
    if let Some(problem) = &status.problem {
        println!("  problem: {problem}");
    }
    if let Some(ahead) = status.clock_ahead {
        println!("  WARNING {}", clock_warning(ahead));
    }
    if let Some(link) = &status.link {
        println!("  this computer: {}", link.name);
        if status.problem.is_some()
            && let Some(at) = link.listed_at
        {
            let ago = format_lasted(Timestamp::now().duration_since(at));
            println!("  machines, as of {ago} ago:");
        } else {
            println!("  machines:");
        }
        print_machines(link);
    }
    print_shared_boards(&status.shared);
    Ok(())
}

/// When the Hub last got a copy of each board that is shared from here, and why not since.
fn print_shared_boards(boards: &[SharedBoard]) {
    if boards.is_empty() {
        return;
    }
    let now = Timestamp::now();
    println!("  shared boards:");
    let slug = boards.iter().map(|board| board.slug.len()).max();
    let slug = slug.unwrap_or_default();
    for board in boards {
        let copied = match board.copied_at {
            Some(at) => format!("last copy {} ago", ago(now.duration_since(at))),
            None => "no copy yet".to_string(),
        };
        println!("    {:<slug$}  {copied}", board.slug);
        if let Some(problem) = &board.problem {
            let failed = ago(now.duration_since(problem.at));
            println!("    {:<slug$}  WARNING {failed} ago: {}", "", problem.text);
        }
    }
}

pub(super) fn clock_warning(ahead: SignedDuration) -> String {
    let (minutes, direction) = (
        format_lasted(ahead.abs()),
        if ahead.is_positive() {
            "ahead of"
        } else {
            "behind"
        },
    );
    format!(
        "the clock of this computer is {minutes} {direction} that of the hub; \
         have both set their time automatically"
    )
}

fn print_machines(link: &HubLink) {
    let now = Timestamp::now();
    let widest = |text: fn(&crate::domain::Machine) -> &str| {
        let widths = link.machines.iter().map(|machine| text(machine).len());
        widths.max().unwrap_or_default()
    };
    let name = widest(|machine| &machine.name);
    let platform = widest(|machine| machine.platform.as_deref().unwrap_or("-"));
    let version = widest(|machine| machine.program_version.as_deref().unwrap_or("-"));
    for machine in &link.machines {
        println!(
            "    {:<name$}  {:<platform$}  {:<version$}  {}",
            machine.name,
            machine.platform.as_deref().unwrap_or("-"),
            machine.program_version.as_deref().unwrap_or("-"),
            presence_text(link.presence(&machine.name, now)),
        );
    }
}

/// Where a Machine is, in a few words.
pub(super) fn presence_text(presence: Presence) -> String {
    match presence {
        Presence::Here => "this computer".to_string(),
        Presence::Online => "online".to_string(),
        Presence::Offline(lasted) => format!("offline {}", format_lasted(lasted)),
        Presence::NeverConnected => "not connected yet".to_string(),
        Presence::Unknown => "unknown".to_string(),
        Presence::NotRegistered => "not registered".to_string(),
    }
}

fn status_json(status: Option<&HubStatus>) -> serde_json::Value {
    let Some(status) = status else {
        return serde_json::json!({ "connected": false });
    };
    let now = Timestamp::now();
    let link = status.link.as_ref();
    let machines = link.into_iter().flat_map(|link| {
        link.machines.iter().map(|machine| {
            let state = match link.presence(&machine.name, now) {
                Presence::Here if status.problem.is_some() => "unknown",
                Presence::Here | Presence::Online => "online",
                Presence::Offline(_) => "offline",
                Presence::NeverConnected => "never_connected",
                Presence::Unknown | Presence::NotRegistered => "unknown",
            };
            serde_json::json!({
                "name": machine.name,
                "this_computer": link.is_this(&machine.name),
                "platform": machine.platform,
                "program_version": machine.program_version,
                "state": state,
                "last_seen_at": machine.last_seen_at.map(|at| at.to_string()),
            })
        })
    });
    let problem = status.problem.as_ref();
    serde_json::json!({
        "connected": true,
        "url": status.url.as_str(),
        "machine": link.map(|link| &link.name),
        "can_invite": link.is_some_and(|link| link.can_invite),
        "problem": problem.map(|problem| serde_json::json!({
            "kind": problem.kind(),
            "message": problem.to_string(),
        })),
        "clock_ahead_seconds": status.clock_ahead.map(|ahead| ahead.as_secs()),
        "listed_at": link.and_then(|link| link.listed_at).map(|at| at.to_string()),
        "machines": machines.collect::<Vec<_>>(),
        "shared_boards": status.shared.iter().map(shared_json).collect::<Vec<_>>(),
    })
}

/// How it goes with the copies of a Shared Board, for programs.
pub(super) fn shared_json(board: &SharedBoard) -> serde_json::Value {
    serde_json::json!({
        "board": board.slug,
        "last_copy_at": board.copied_at.map(|at| at.to_string()),
        "problem": board.problem.as_ref().map(|problem| serde_json::json!({
            "message": problem.text,
            "at": problem.at.to_string(),
        })),
    })
}

fn invite(args: HubNameArgs) -> anyhow::Result<()> {
    let invitation = hub::invite(&mut open()?, &args.name)?;
    // Alone on stdout, so that it can go to the clipboard without being shown at all.
    println!("{}", invitation.code);
    eprintln!(
        "\nThis code is a key: whoever has it can connect as {name} and send work to your \
         machines.\nIt is not shown again. Pass it on in a way that nobody else can read, and \
         run on {name}:\n  herdr-scrum hub connect -\nthen paste it. \
         `herdr-scrum hub revoke {name}` makes it worthless.",
        name = args.name
    );
    if invitation.is_local {
        eprintln!(
            "warning: the address of the hub in this code leads to this computer only; for \
             another one, connect this computer with an address that both can reach"
        );
    }
    Ok(())
}

fn revoke(args: HubNameArgs) -> anyhow::Result<()> {
    hub::revoke(&mut open()?, &args.name)?;
    println!(
        "revoked {}; the hub accepts nothing from it any more. Items stay assigned to it \
         until you change them",
        args.name
    );
    Ok(())
}

fn disconnect() -> anyhow::Result<()> {
    let mut store = open()?;
    let shared: Vec<String> = store
        .shared_boards()?
        .into_iter()
        .map(|board| board.slug)
        .collect();
    let Some(link) = hub::disconnect(&mut store)? else {
        println!("this computer is not connected to a hub");
        return Ok(());
    };
    println!(
        "disconnected; this computer has forgotten its token and its key. The hub still lists \
         {name}",
        name = link.name
    );
    if !shared.is_empty() {
        println!(
            "no board is shared from here any more ({}); the hub keeps what it has of them \
             until {} is revoked",
            shared.join(", "),
            link.name
        );
    }
    if link.can_invite {
        println!(
            "this was the first machine: to use the hub again, connect it with a new code from \
             the hub, then invite the others again, because they need its new key"
        );
    } else {
        println!(
            "run `herdr-scrum hub revoke {}` on the first machine to remove it there",
            link.name
        );
    }
    Ok(())
}
