//! `hub`: connecting this computer to the Hub, inviting and revoking Machines, and how the
//! connection is.

use std::io::{BufRead, IsTerminal, Read, Write};

use anyhow::{Context, bail};
use jiff::{SignedDuration, Timestamp, ZonedDateTime};
use unicode_width::UnicodeWidthStr;

use super::base_branches;
use super::context::{Ctx, as_of};
use super::leaving;
use super::machine_look;
use super::watch::{self, ago};
use crate::cli::{
    HubArgs, HubAwayArgs, HubBackArgs, HubCommand, HubConnectArgs, HubDisconnectArgs, HubNameArgs,
    HubReworkArgs, HubStatusArgs,
};
use crate::config::{Config, MachineConfig};
use crate::domain::facilitator::format_lasted;
use crate::domain::{Away, HubLink, JoinedBoard, MessageStatus, Presence, SharedBoard};
use crate::output;
use crate::service::away::{ItemThere, SendAway, call_back, send_away};
use crate::service::changes;
use crate::service::deliver_prompts;
use crate::service::finished_elsewhere::{self, Cleaned, CleanedUp, Kept};
use crate::service::focus_requests;
use crate::service::hub::{self, HubStatus, NotStopped};
use crate::service::joined_boards::JoinedStatus;
use crate::service::live_connection::{self, End, LiveState, LiveStatus};
use crate::service::progress_back;
use crate::service::received_rework;
use crate::service::saved_progress;
use crate::service::settling_since;
use crate::service::watch::{BackgroundTimer, TimerStatus};
use crate::store::Store;

const NOT_CONNECTED: &str = "not connected (`herdr-scrum hub connect CODE`)";

pub fn run(args: HubArgs, ctx: Ctx<'_>) -> anyhow::Result<()> {
    match args.command {
        HubCommand::Machine(args) => machine_look::run(args, ctx.board),
        HubCommand::Connect(args) => connect(args),
        HubCommand::Status(args) => status(args),
        HubCommand::Invite(args) => invite(args),
        HubCommand::Revoke(args) => revoke(args),
        HubCommand::Away(args) => away(&args),
        HubCommand::Back(args) => back(&args),
        HubCommand::Disconnect(args) => disconnect(&args),
        HubCommand::Follow(args) => base_branches::run(args),
        HubCommand::CleanUp => clean_up(),
        HubCommand::TellProgress => {
            let told = progress_back::tell(&mut open()?)?;
            println!("messages written: {told}");
            Ok(())
        }
        HubCommand::KeepProgress => saved_progress::keep(&mut open()?),
        HubCommand::Rework(args) => rework(&args),
        HubCommand::Run => stay_connected(),
        HubCommand::Deliver(args) => deliver_prompts(&mut open()?, args.item),
        HubCommand::ShowAgent => focus_requests::show(&mut open()?),
        HubCommand::MakeChanges => changes::make(&mut open()?, &Config::load),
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
    print_machines(&link, &Config::load(), false);
    if link.can_invite {
        println!("`herdr-scrum hub invite NAME` makes a connection code for another computer");
    }
    if is_stranger {
        eprintln!(
            "warning: this computer has made a new signing key, which the other machines do not \
             have; run `herdr-scrum hub revoke NAME` for each of them, then invite it again"
        );
    }
    let timer = install_connection();
    if !timer.works() {
        eprintln!("warning: {TIMER_WARNING}");
    }
    Ok(())
}

/// Install the Live Connection if it is missing next to a Background Timer, which was installed
/// before there was a Hub. Whether there is to be a timer at all is up to the human.
///
/// This computer is connected in any case, so what goes wrong here is only a warning.
fn install_connection() -> TimerStatus {
    let timer = BackgroundTimer::new();
    let status = timer.status();
    if connection_works(&status) {
        return status;
    }
    match timer.install_connection() {
        Ok(true) => {
            let status = timer.status();
            watch::print_installed_connection(&status);
            status
        }
        Ok(false) => status,
        Err(error) => {
            eprintln!(
                "warning: the live connection could not be installed, so changes arrive once a \
                 minute instead of within seconds; run `herdr-scrum watch install`: {error:#}"
            );
            status
        }
    }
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

pub(super) const TIMER_WARNING: &str = "the background timer does not run, so the other machines will see this computer as offline; \
     run `herdr-scrum watch install`";

/// What keeps this computer, which is connected to a Hub, from what the others do. Without
/// the Background Timer they take it for Offline.
pub(super) fn timer_warning(timer: &TimerStatus) -> Option<&'static str> {
    if !timer.works() {
        return Some(TIMER_WARNING);
    }
    (!connection_works(timer)).then_some(
        "the live connection does not run, so changes arrive once a minute instead of within \
         seconds; run `herdr-scrum watch install`",
    )
}

fn connection_works(timer: &TimerStatus) -> bool {
    let connection = timer.live_connection.as_ref();
    connection.is_some_and(|connection| connection.works())
}

fn status(args: HubStatusArgs) -> anyhow::Result<()> {
    let mut store = Store::open_default_for_reading().context("open scrum database")?;
    let status = hub::status(&mut store)?;
    let config = Config::load();
    if args.json {
        let mut json = status_json(status.as_ref(), &config);
        if let Some(status) = &status {
            add_base_branches(&mut json, status, &store, &config);
        }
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
    }
    if let Some(at) = status.said_away {
        println!(
            "    it has said at {} that it is away; `herdr-scrum hub back` says that it is back",
            as_of(at)
        );
    }
    print_live(&status.live);
    print_messages(&status.messages);
    print_progress("unfinished work not sent", &status.progress_not_sent);
    print_progress("unfinished work not saved", &status.progress_not_saved);
    if let Some(link) = &status.link {
        if status.problem.is_some()
            && let Some(at) = link.listed_at
        {
            let ago = format_lasted(Timestamp::now().duration_since(at));
            println!("  machines, as of {ago} ago:");
        } else {
            println!("  machines:");
        }
        print_machines(link, &config, true);
    }
    print_shared_boards(&status.shared, &store, &config);
    print_joined_boards(&status.joined, &store);
    Ok(())
}

fn add_base_branches(
    json: &mut serde_json::Value,
    status: &HubStatus,
    store: &Store,
    config: &Config,
) {
    for (index, board) in status.shared.iter().enumerate() {
        json["shared_boards"][index]["base_branch"] =
            base_branches::json_elsewhere(store, board, config);
    }
    for (index, board) in status.joined.iter().enumerate() {
        json["joined_boards"][index]["base_branch"] =
            base_branches::json_here(store, &board.joined);
    }
}

/// When the Hub last got a copy of each board that is shared from here, and why not since, and
/// how far the other Machines are with its Base Branch.
fn print_shared_boards(boards: &[SharedBoard], store: &Store, config: &Config) {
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
        for line in base_branches::lines_elsewhere(store, board, config) {
            println!("    {:<slug$}  {line}", "");
        }
    }
}

/// From when the copy is that this computer has of each board that it has joined, and how far
/// the Base Branch is here.
fn print_joined_boards(boards: &[JoinedStatus], store: &Store) {
    if boards.is_empty() {
        return;
    }
    println!("  joined boards:");
    let slug = boards.iter().map(|board| board.joined.slug.len()).max();
    let slug = slug.unwrap_or_default();
    for board in boards {
        let copy = match board.made_at {
            Some(at) => format!("as of {}", as_of(at)),
            None => "no copy yet".to_string(),
        };
        let JoinedBoard {
            slug: name,
            main_machine,
            ..
        } = &board.joined;
        println!("    {name:<slug$}  on {main_machine}, {copy}");
        if let Some(trouble) = &board.trouble {
            println!("    {:<slug$}  WARNING {trouble}", "");
        }
        if let Some(line) = base_branches::line_here(store, &board.joined) {
            println!("    {:<slug$}  {line}", "");
        }
    }
}

fn print_live(live: &LiveStatus) {
    let since = |at| ago(Timestamp::now().duration_since(at));
    let lasted = live.since.map_or("?".to_string(), since);
    match live.state {
        LiveState::Off => println!("  live connection: off (`herdr-scrum watch install`)"),
        LiveState::Connected => println!("  live connection: on for {lasted}"),
        LiveState::Disconnected => println!("  live connection: down for {lasted}"),
    }
    if let Some((at, problem)) = &live.last_problem {
        println!("    last problem, {} ago: {problem}", since(*at));
    }
}

/// What the other Machines have not been told yet, and what went wrong with a message.
fn print_messages(messages: &MessageStatus) {
    let since = |at| ago(Timestamp::now().duration_since(at));
    match messages.oldest_unsent {
        Some(oldest) => println!(
            "  messages: {} not sent yet, the oldest for {}",
            messages.unsent,
            since(oldest)
        ),
        None => println!("  messages: all sent"),
    }
    if let Some((at, problem)) = &messages.last_problem {
        println!("    last problem, {} ago: {problem}", since(*at));
    }
}

/// What is missing of the Saved Progress of items, if anything.
fn print_progress(what: &str, problems: &[String]) {
    if !problems.is_empty() {
        println!("  {what}:");
    }
    for problem in problems {
        println!("    WARNING {problem}");
    }
}

fn messages_json(messages: &MessageStatus) -> serde_json::Value {
    serde_json::json!({
        "unsent": messages.unsent,
        "oldest_unsent_at": messages.oldest_unsent.map(|at| at.to_string()),
        "last_problem": messages.last_problem.as_ref().map(|(at, problem)| serde_json::json!({
            "at": at.to_string(),
            "message": problem,
        })),
    })
}

fn live_json(live: &LiveStatus) -> serde_json::Value {
    serde_json::json!({
        "state": match live.state {
            LiveState::Off => "off",
            LiveState::Connected => "connected",
            LiveState::Disconnected => "disconnected",
        },
        "since": live.since.map(|at| at.to_string()),
        "last_problem": live.last_problem.as_ref().map(|(at, problem)| serde_json::json!({
            "at": at.to_string(),
            "message": problem,
        })),
    })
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

fn print_machines(link: &HubLink, config: &Config, with_alias: bool) {
    let now = Timestamp::now();
    let widest = |text: fn(&crate::domain::Machine) -> &str| {
        let widths = link.machines.iter().map(|machine| text(machine).len());
        widths.max().unwrap_or_default()
    };
    let labels: Vec<String> = link
        .machines
        .iter()
        .map(|machine| {
            let alias = with_alias
                .then(|| config.machine(&machine.name).alias)
                .flatten();
            match alias {
                Some(alias) => format!("{} ({alias})", machine.name),
                None => machine.name.clone(),
            }
        })
        .collect();
    let name = labels.iter().map(|label| label.width()).max().unwrap_or(0);
    let blank = " ".repeat(name);
    let platform = widest(|machine| machine.platform.as_deref().unwrap_or("-"));
    let version = widest(|machine| machine.program_version.as_deref().unwrap_or("-"));
    for (machine, label) in link.machines.iter().zip(&labels) {
        let padding = " ".repeat(name.saturating_sub(label.width()));
        println!(
            "    {label}{padding}  {:<platform$}  {:<version$}  {}{}",
            machine.platform.as_deref().unwrap_or("-"),
            machine.program_version.as_deref().unwrap_or("-"),
            presence_text(link.presence(&machine.name, now)),
            settings_text(&config.machine(&machine.name), link.is_this(&machine.name))
                .map(|settings| format!("  {settings}"))
                .unwrap_or_default(),
        );
        if let Some(away) = machine.away {
            println!("    {blank}  {}", away_text(&machine.name, away));
        }
        let settings = config.machine(&machine.name);
        if settings.may_change && link.is_this(&machine.name) {
            println!("    {blank}  {NO_EFFECT_HERE}");
        }
        if let Some(since) = settling_since(link, &settings, &machine.name, now) {
            let since = as_of(since);
            println!(
                "    {blank}  back since {since}: the queue chooses it again after 5 minutes \
                 online"
            );
        }
        if let Some(late) = late_text(link, &machine.name, now) {
            println!("    {blank}  {late}");
        }
    }
}

/// What to say if the settings of the Main Machine let it change its own boards.
pub(super) const NO_EFFECT_HERE: &str =
    "may_change has no effect for this computer itself: it can always change its boards";

/// What the human wants of a Machine other than of all, in a few words.
pub(super) fn settings_text(settings: &MachineConfig, is_here: bool) -> Option<String> {
    let priority = settings.own_priority();
    let priority = priority.map(|priority| format!("priority {priority}"));
    let excluded = (!settings.assign).then(|| "no new items".to_string());
    let limit = settings.max_difficulty;
    let limit = limit.map(|limit| format!("up to {limit}"));
    let hand_over = settings.hand_over_after();
    let hand_over = hand_over.map(|after| format!("hands over after {}", format_lasted(after)));
    let texts = priority.into_iter().chain(limit).chain(excluded);
    let may_change = settings.may_change && !is_here;
    let may_change = may_change.then(|| "may change the boards of this computer".to_string());
    let texts: Vec<String> = texts.chain(hand_over).chain(may_change).collect();
    (!texts.is_empty()).then(|| texts.join(", "))
}

/// Since when a Machine is away, and what that means for the items that it has.
fn away_text(name: &str, away: Away) -> String {
    let since = as_of(away.since);
    let back = format!("`herdr-scrum hub back {name}`");
    if away.keep {
        format!("away since {since}: it finishes what it has and gets no new items until {back}")
    } else {
        format!("away since {since}: it gets no items until {back}")
    }
}

/// What there is to say about a Machine that is online, and late because it has no Live
/// Connection: what it comes to, and what helps.
pub(super) fn late_text(link: &HubLink, name: &str, now: Timestamp) -> Option<String> {
    let lasted = ago(now.duration_since(link.late_since(name, now)?));
    Some(format!(
        "no live connection for {lasted}, so it is up to a minute late; \
         run `herdr-scrum watch install` on {name}"
    ))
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

fn status_json(status: Option<&HubStatus>, config: &Config) -> serde_json::Value {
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
            let settings = config.machine(&machine.name);
            serde_json::json!({
                "name": machine.name,
                "alias": settings.alias,
                "this_computer": link.is_this(&machine.name),
                "platform": machine.platform,
                "program_version": machine.program_version,
                "state": state,
                "last_seen_at": machine.last_seen_at.map(|at| at.to_string()),
                "priority": settings.rank(),
                "assign": settings.assign,
                "max_difficulty": settings.max_difficulty,
                "hand_over_after_mins": settings.hand_over_after_mins,
                "may_change": settings.may_change && !link.is_this(&machine.name),
                "away": machine.away.map(away_json),
                "back_since": settling_since(link, &settings, &machine.name, now)
                    .map(|at| at.to_string()),
                "without_live_connection_since": link
                    .late_since(&machine.name, now)
                    .map(|at| at.to_string()),
            })
        })
    });
    let problem = status.problem.as_ref();
    serde_json::json!({
        "connected": true,
        "url": status.url.as_str(),
        "machine": link.map(|link| &link.name),
        "can_invite": link.is_some_and(|link| link.can_invite),
        "said_away_at": status.said_away.map(|at| at.to_string()),
        "problem": problem.map(|problem| serde_json::json!({
            "kind": problem.kind(),
            "message": problem.to_string(),
        })),
        "live_connection": live_json(&status.live),
        "messages": messages_json(&status.messages),
        "progress_not_sent": status.progress_not_sent,
        "progress_not_saved": status.progress_not_saved,
        "clock_ahead_seconds": status.clock_ahead.map(|ahead| ahead.as_secs()),
        "listed_at": link.and_then(|link| link.listed_at).map(|at| at.to_string()),
        "machines": machines.collect::<Vec<_>>(),
        "shared_boards": status.shared.iter().map(shared_json).collect::<Vec<_>>(),
        "joined_boards": status.joined.iter().map(|board| {
            let trouble = board.trouble.as_ref().map(ToString::to_string);
            joined_json(&board.joined, board.made_at, trouble.as_deref())
        }).collect::<Vec<_>>(),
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

/// The same for a joined board and the copy of it that is here.
pub(super) fn joined_json(
    joined: &JoinedBoard,
    made_at: Option<Timestamp>,
    trouble: Option<&str>,
) -> serde_json::Value {
    serde_json::json!({
        "board": joined.slug,
        "main_machine": joined.main_machine,
        "as_of": made_at.map(|at| at.to_string()),
        "problem": trouble,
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

fn away_json(away: Away) -> serde_json::Value {
    serde_json::json!({ "since": away.since.to_string(), "keep": away.keep })
}

/// The name of the Machine that is meant, unless that is this computer: it can be named or not.
fn another<'a>(store: &Store, name: Option<&'a str>) -> anyhow::Result<Option<&'a str>> {
    let this = store.hub()?;
    Ok(name.filter(|name| !this.is_some_and(|link| link.is_this(name))))
}

/// Show what becomes of the items of a Machine, ask if any goes on elsewhere, and send it away.
fn away(args: &HubAwayArgs) -> anyhow::Result<()> {
    let mut store = open()?;
    let Some(name) = another(&store, args.name.as_deref())? else {
        return leaving::away(&mut store, args);
    };
    let config = Config::load();
    let plan = SendAway::of(&store, &config, name)?;
    // Not to stdout, which is for the result.
    for (text, items) in plan.groups(args.keep, as_of) {
        eprintln!("{text}");
        for item in items {
            eprintln!("  {item}");
        }
    }
    for text in plan.rest(args.keep) {
        eprintln!("{text}");
    }
    if !args.keep && !args.yes && plan.hands_over() {
        confirm_away(name)?;
    }

    let sent = send_away(&mut store, &config, name, args.keep)?;
    if args.json {
        let since = store.hub()?.and_then(|link| link.away(name));
        let names = |items: &[ItemThere]| items.iter().map(ItemThere::name).collect::<Vec<_>>();
        let json = serde_json::json!({
            "machine": name,
            "away": since.map(away_json),
            "handed_over": sent.handed_over,
            "staying": sent.staying,
            "in_review": names(&plan.reported),
            "waiting_for_it": names(&plan.waiting),
        });
        println!("{}", serde_json::to_string_pretty(&json)?);
    } else {
        println!("{name} is away; `herdr-scrum hub back {name}` says that it is back");
        if !sent.handed_over.is_empty() {
            let items = sent.handed_over.join(", ");
            println!("on their way to another machine: {items}");
        }
        if !args.keep && !sent.staying.is_empty() {
            let items = sent.staying.join(", ");
            println!("no other machine could go on with these, so they stay there: {items}");
        }
        for (item, saved) in &sent.saved {
            println!("{item}: {saved}");
        }
    }
    for warning in &sent.progress.warnings {
        eprintln!("warning: {warning}");
    }
    if !sent.is_seen_to {
        eprintln!("warning: {TIMER_WARNING}");
    }
    Ok(())
}

pub(super) fn confirm_away(name: &str) -> anyhow::Result<()> {
    let stdin = std::io::stdin();
    if !stdin.is_terminal() || !output::stderr().is_terminal() {
        bail!(
            "{name} stays as it is: confirm it in a terminal, or pass --yes; `--keep` leaves the \
             items there"
        );
    }
    eprint!("Send {name} away? [y/N] ");
    output::stderr().flush()?;
    let mut answer = String::new();
    stdin.read_line(&mut answer).context("read the answer")?;
    if !matches!(answer.trim(), "y" | "Y" | "yes") {
        bail!("{name} stays as it is");
    }
    Ok(())
}

fn back(args: &HubBackArgs) -> anyhow::Result<()> {
    let mut store = open()?;
    let Some(name) = another(&store, args.name.as_deref())? else {
        return leaving::back(&mut store, args.json);
    };
    let was_away = call_back(&mut store, name)?;
    if args.json {
        let json = serde_json::json!({ "machine": name, "was_away": was_away });
        println!("{}", serde_json::to_string_pretty(&json)?);
    } else if was_away {
        println!("{name} is back and gets items again");
    } else {
        println!("{name} was not away");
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

/// Tell the human what a finished item has left here, once the board or the connection is gone.
pub(super) fn warn_finished(item: &Cleaned) {
    match &item.outcome {
        CleanedUp::Removed => {}
        CleanedUp::Kept(Kept { what, why }) => eprintln!(
            "warning: {} on board {} is finished, but {what} stays here: {why}",
            item.key, item.board
        ),
        CleanedUp::NotYet(why) => eprintln!(
            "warning: the agent of {} on board {} may still be at work; close its pane yourself: \
             {why}",
            item.key, item.board
        ),
    }
}

/// Nobody waits for this or reads it, unless a human wants to know why something is still there.
fn clean_up() -> anyhow::Result<()> {
    let cleaned_up = finished_elsewhere::clean_up(&mut open()?, &Config::load())?;
    for (key, outcome) in cleaned_up {
        match outcome {
            CleanedUp::Removed => println!("{key}: removed"),
            CleanedUp::Kept(Kept { what, why }) => println!("{key}: {what} stays here: {why}"),
            CleanedUp::NotYet(why) => eprintln!("{key}: its agent could not be stopped: {why}"),
        }
    }
    Ok(())
}

fn rework(args: &HubReworkArgs) -> anyhow::Result<()> {
    let config = Config::load();
    let outcome = received_rework::go_on(&mut open()?, &config, &args.dispatch)?;
    if config.settings_unreadable {
        println!("config.toml cannot be read; the Rework waits until the file is corrected");
        return Ok(());
    }
    match outcome {
        Some(outcome) => println!("{}: {} has the reason", outcome.item.key, outcome.agent),
        None => println!("there is no rework to begin"),
    }
    Ok(())
}

fn disconnect(args: &HubDisconnectArgs) -> anyhow::Result<()> {
    let mut store = open()?;
    let config = Config::load();
    if args.force {
        let given_up = hub::give_up_items(&mut store, &config)?;
        for NotStopped { board, key, why } in given_up.not_stopped {
            eprintln!(
                "warning: the agent of {key} on board {board} may still be at work; close its \
                 pane yourself: {why}"
            );
        }
        for item in &given_up.finished {
            warn_finished(item);
        }
    }
    for (machine, key) in hub::tell_what_is_taken_back(&mut store, &config)? {
        eprintln!(
            "warning: {machine} does not know yet that you have taken back {key}; stop its \
             agent there yourself"
        );
    }
    let shared: Vec<String> = store
        .shared_boards()?
        .into_iter()
        .map(|board| board.slug)
        .collect();
    let joined: Vec<String> = store
        .joined_boards()?
        .into_iter()
        .map(|board| board.slug)
        .collect();
    let link = if args.force {
        hub::disconnect_anyway(&mut store)?
    } else {
        let disconnected = hub::disconnect(&mut store, &config)?;
        for item in &disconnected.finished {
            warn_finished(item);
        }
        disconnected.link
    };
    if let Err(error) = BackgroundTimer::new().uninstall_connection() {
        eprintln!(
            "warning: the live connection is still installed, although it has nothing to do any \
             more: {error:#}; `herdr-scrum watch install` removes it and keeps the timer"
        );
    }
    let Some(link) = link else {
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
    if !joined.is_empty() {
        println!(
            "boards of other machines are not shown here any more: {}",
            joined.join(", ")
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

/// What launchd or systemd runs. Nobody watches, so it only prints what changes.
fn stay_connected() -> anyhow::Result<()> {
    // First, because an update may replace this build at any time.
    let build = BackgroundTimer::new().linked_build();
    let is_replaced = || build.as_ref().is_some_and(|build| build.is_replaced());
    // The log file of launchd has no times.
    let say = |text: &str| {
        println!(
            "{} {text}",
            ZonedDateTime::now().strftime("%Y-%m-%d %H:%M:%S")
        );
    };
    let mut store = Store::open_default_for_reading().context("open scrum database")?;
    let config = || Config::try_load().ok();
    match live_connection::run(&mut store, config, is_replaced, say)? {
        End::Disconnected => say("this computer is not connected to the hub any more"),
        End::NotConnected => bail!("this computer is {NOT_CONNECTED}"),
        End::AlreadyRuns => bail!("the live connection of this computer already runs"),
        End::Replaced => say("this build was replaced; the new one goes on"),
    }
    Ok(())
}
