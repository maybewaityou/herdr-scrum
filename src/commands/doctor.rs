//! `doctor`: what is wrong with the settings, Herdr, Git, the Hub and the Background Timer on this
//! computer.

use std::collections::HashMap;
use std::process::Command;
use std::time::Duration;

use jiff::Timestamp;

use super::hub::{NO_EFFECT_HERE, clock_warning, late_text, settings_text, timer_warning};
use super::watch;
use crate::cli;
use crate::config;
use crate::domain::{Board, HubLink};
use crate::herdr::{Herdr, PluginContext};
use crate::process::output_within;
use crate::service::git_version::is_older;
use crate::service::hub::{self, PROTOCOL};
use crate::service::missing_repo;
use crate::service::quota;
use crate::service::watch::{BackgroundTimer, TimerStatus, has_watcher};
use crate::store::Store;
use crate::tui::app::Keymap;

pub fn run() -> anyhow::Result<()> {
    println!("herdr-scrum {}", cli::VERSION);
    println!("plugin id: {}", config::PLUGIN_ID);
    println!("herdr binary: {}", config::herdr_bin_path());
    println!("socket: {}", config::socket_path().display());
    println!("config dir: {}", config::plugin_config_dir().display());

    let loaded = config::Config::try_load();
    match &loaded {
        Ok(config) => {
            println!(
                "config: OK ({})",
                config::plugin_config_dir().join("config.toml").display()
            );
            for ignored in Keymap::ignored(config) {
                println!("config: WARNING {ignored}");
            }
            match config.start_prompt_template() {
                Ok(Some(template)) => {
                    let unknown = crate::service::unknown_prompt_placeholders(&template);
                    if unknown.is_empty() {
                        println!(
                            "start prompt template: custom ({} chars)",
                            template.chars().count()
                        );
                    } else {
                        println!(
                            "start prompt template: custom; unknown placeholders: {}",
                            unknown.join(", ")
                        );
                    }
                }
                Ok(None) => println!("start prompt template: default"),
                Err(error) => println!("start prompt template: ERROR {error}"),
            }
            println!("agent language: {}", config.agent_language().label());
            report_dod(config);
            report_dor(&config.dor);
            report_automatic_review(config);
            report_fallback(config);
            report_facilitator(config);
            report_agent_tests(config);
            report_unknown_boards(config);
        }
        Err(error) => println!("config: ERROR {error}"),
    }
    let timer = BackgroundTimer::new().status();
    println!("background timer: {}", watch::describe(&timer));
    if let Ok(config) = &loaded
        && !timer.works()
    {
        report_idle_facilitator(config);
    }
    if let Some(connection) = &timer.live_connection {
        let described = watch::describe_connection(timer.scheduler, connection);
        println!("live connection: {described}");
    }
    let link = report_hub(&timer);
    if let Ok(config) = &loaded {
        report_machines(config, link.as_ref());
    }
    println!("state dir: {}", config::plugin_state_dir().display());
    println!("database: {}", config::db_path().display());

    let planner = loaded.unwrap_or_default().sprint_planner.resolve();
    println!("sprint planner: {:?} ({})", planner.kind, planner.program);

    match PluginContext::from_env() {
        Some(context) => {
            println!(
                "plugin context: workspace={} pane={} cwd={}",
                context.workspace_id.as_deref().unwrap_or("-"),
                context.focused_pane_id.as_deref().unwrap_or("-"),
                context.workspace_cwd.as_deref().unwrap_or("-"),
            );
        }
        None => println!("plugin context: not set (run from a Herdr plugin action to populate it)"),
    }

    match Store::open_default_for_reading() {
        Ok(store) => match store.list_boards() {
            Ok(boards) => {
                println!("boards: {}", boards.len());
                report_missing_repos(&boards);
            }
            Err(error) => println!("boards: ERROR {error}"),
        },
        Err(error) => println!("database: ERROR {error}"),
    }

    report_git();
    let herdr = Herdr::new();

    match herdr.version() {
        Ok(version) if is_older(&version, config::MIN_HERDR_VERSION) => println!(
            "herdr version: {version} (WARNING: requires >= {})",
            config::MIN_HERDR_VERSION
        ),
        Ok(version) => println!("herdr version: {version}"),
        Err(error) => println!("herdr version: ERROR {error}"),
    }

    match herdr.workspaces() {
        Ok(list) => println!("workspaces: {}", list.workspaces.len()),
        Err(error) => println!("workspaces: ERROR {error}"),
    }

    match herdr.agents() {
        Ok(list) => println!("agents: {}", list.agents.len()),
        Err(error) => println!("agents: ERROR {error}"),
    }

    Ok(())
}

/// The version of Git, and what does not work if it is too old.
fn report_git() {
    // More than enough for this, also on a busy computer.
    let limit = Duration::from_secs(10);
    let version = match output_within(Command::new("git").arg("--version"), limit) {
        Ok(Some(output)) if output.status.success() => {
            let said = String::from_utf8_lossy(&output.stdout);
            let said = said.trim();
            said.strip_prefix("git version ")
                .unwrap_or(said)
                .to_string()
        }
        Ok(Some(output)) => {
            let problem = String::from_utf8_lossy(&output.stderr);
            return println!("git version: ERROR {}", problem.trim());
        }
        Ok(None) => return println!("git version: ERROR no answer within {limit:?}"),
        Err(error) => return println!("git version: ERROR {error}"),
    };
    let minimum = config::MIN_GIT_VERSION;
    if is_older(&version, minimum) {
        println!(
            "git version: {version} (WARNING: requires >= {minimum}; with this one, the base \
             branch of a board from another machine may not follow, and other things can fail)"
        );
    } else if is_older(&version, config::REDO_GIT_VERSION) {
        println!(
            "git version: {version} (with {} or newer, the board also says which files a merge \
             commit changes beyond the merge)",
            config::REDO_GIT_VERSION
        );
    } else {
        println!("git version: {version}");
    }
}

/// Ask the Hub, if this computer is connected to one. Otherwise there is nothing to say.
/// Returns the Machines as the Hub listed them now, or `None` when it did not answer this time.
fn report_hub(timer: &TimerStatus) -> Option<HubLink> {
    let status = Store::open_default_for_reading()
        .map_err(anyhow::Error::from)
        .and_then(|mut store| hub::status(&mut store));
    let status = match status {
        Ok(Some(status)) => status,
        Ok(None) => return None,
        Err(error) => {
            println!("hub: ERROR {error:#}");
            return None;
        }
    };
    let url = &status.url;
    match (&status.problem, &status.link) {
        (Some(problem), _) => println!("hub: ERROR {problem} ({url})"),
        (None, link) => println!(
            "hub: OK ({url}; this computer is {}; protocol version {PROTOCOL})",
            link.as_ref().map_or("unknown", |link| &link.name)
        ),
    }
    if let Some(ahead) = status.clock_ahead {
        println!("hub: WARNING {}", clock_warning(ahead));
    }
    if let Some(warning) = timer_warning(timer) {
        println!("hub: WARNING {warning}");
    }
    if let Some(link) = &status.link {
        let now = Timestamp::now();
        for machine in &link.machines {
            if let Some(late) = late_text(link, &machine.name, now) {
                println!("hub: WARNING {} has had {late}", machine.name);
            }
        }
    }
    // A list from an earlier answer says nothing about which Machines the Hub knows now.
    if status.problem.is_some() {
        return None;
    }
    status.link
}

/// What `[machines]` says other than what holds for every Machine, and names that the Hub does
/// not know, for example after a typo.
fn report_machines(config: &config::Config, link: Option<&HubLink>) {
    for (name, settings) in &config.machines {
        if link.is_some_and(|link| link.machine(name).is_none()) {
            println!("[machines.{name}]: WARNING the hub knows no machine with this name");
            continue;
        }
        let is_here = link.is_some_and(|link| link.is_this(name));
        if let Some(settings) = settings_text(settings, is_here) {
            println!("[machines.{name}]: OK ({settings})");
        }
        if settings.may_change && is_here {
            println!("[machines.{name}]: WARNING {NO_EFFECT_HERE}");
        }
    }
}

/// Validate `[dod]` and every `[boards.<slug>.dod]` override.
fn report_dod(config: &config::Config) {
    let mut sections: Vec<(String, &config::DodConfig)> = vec![("dod".to_string(), &config.dod)];
    let mut overrides: Vec<_> = config
        .boards
        .iter()
        .filter_map(|(slug, overrides)| overrides.dod.as_ref().map(|dod| (slug, dod)))
        .collect();
    overrides.sort_by(|left, right| left.0.cmp(right.0));
    for (slug, dod) in overrides {
        sections.push((format!("boards.{slug}.dod"), dod));
    }

    for (name, dod) in sections {
        let checks = dod
            .items
            .iter()
            .filter(|item| item.check().is_some())
            .count();
        let mut problems = dod.problems();
        if name != "dod" && dod.max_running.is_some() {
            problems.push(
                "max_running has no effect here: it is about all boards, so set it under [dod]"
                    .to_string(),
            );
        }
        if dod.is_empty() && name == "dod" && problems.is_empty() {
            println!("definition of done: not configured");
            continue;
        }
        if problems.is_empty() {
            println!(
                "[{name}]: OK ({} item(s), {checks} with checks, enforce = {})",
                dod.items.len(),
                dod.enforce.as_str()
            );
        } else {
            println!("[{name}]: WARNING {}", problems.join("; "));
        }
    }
    if let Some(max) = config.max_running_checks() {
        let runs = if max == 1 { "run" } else { "runs" };
        println!("check queue: at most {max} {runs} of checks at a time on this computer");
    }
}

/// Where items are reviewed or accepted without a human.
fn report_automatic_review(config: &config::Config) {
    let mut boards: Vec<_> = config
        .boards
        .iter()
        .filter(|(_, board)| {
            let review = &board.review;
            review.auto.is_some() || review.auto_done.is_some() || review.max_rework.is_some()
        })
        .map(|(slug, _)| (format!("boards.{slug}.review"), slug.as_str()))
        .collect();
    boards.sort();
    // No board has an empty slug, so that gives the settings all of them share.
    boards.insert(0, ("review".to_string(), ""));

    let without_checks = boards_without_checks(config);

    for (name, slug) in boards {
        let review = config.review_for(slug);
        let mut settings = Vec::new();
        if review.auto {
            settings.push(format!("auto = true, max_rework = {}", review.max_rework));
            if slug.is_empty() {
                if !without_checks.is_empty() {
                    settings.push(format!(
                        "no DoD checks to run before the Reviewer for {}",
                        without_checks.join(", ")
                    ));
                }
            } else if without_checks.iter().any(|it| it == slug) {
                settings.push("no DoD checks to run before the Reviewer".to_string());
            }
        }
        if review.auto_done {
            let accepted = if config.finalize_for(slug).agent.is_some() {
                "auto_done = true: approved items are accepted and merged without a human"
            } else {
                "auto_done = true: approved items are accepted without a human"
            };
            settings.push(accepted.to_string());
        }
        if !settings.is_empty() {
            println!("[{name}]: OK ({})", settings.join(", "));
        }
    }
}

/// The boards that are here, not archived, run Automatic Review and have no Definition of Done
/// checks to run before the Reviewer. A board joined from another Machine does not count: this
/// computer does not review there. A database that cannot be read is reported on its own line.
fn boards_without_checks(config: &config::Config) -> Vec<String> {
    let Ok(store) = Store::open_default_for_reading() else {
        return Vec::new();
    };
    let Ok(boards) = store.list_boards() else {
        return Vec::new();
    };
    let Ok(joined) = store.joined_boards() else {
        return Vec::new();
    };
    let mut slugs: Vec<String> = boards
        .iter()
        .filter(|board| board.archived_at.is_none())
        .filter(|board| !joined.iter().any(|other| other.board_id == board.id))
        .filter(|board| {
            config.review_for(&board.slug).auto && !config.dod_for(&board.slug).gate_active()
        })
        .map(|board| board.slug.clone())
        .collect();
    slugs.sort();
    slugs
}

/// Who reviews next where a fallback is set. Each kind of agent is asked for its quota once.
fn report_fallback(config: &config::Config) {
    let recorded = Store::open_default_for_reading()
        .and_then(|store| store.last_shortage())
        .ok()
        .flatten();
    let mut sections: Vec<_> = config
        .boards
        .iter()
        .filter(|(_, board)| board.review.agent.is_some() || board.review.fallback_agent.is_some())
        .map(|(slug, _)| (format!("boards.{slug}.review"), slug.as_str()))
        .collect();
    sections.sort();
    // As in `report_automatic_review`.
    sections.insert(0, ("review".to_string(), ""));

    let mut known = HashMap::new();
    for (name, slug) in sections {
        let settings = config.review_for(slug);
        let Some(fallback) = &settings.fallback_agent else {
            continue;
        };
        let agent = &settings.agent;
        if fallback == agent {
            println!("[{name}]: WARNING fallback_agent has no effect: it is {agent}, like agent");
            continue;
        }
        let quota = known
            .entry(agent.clone())
            .or_insert_with(|| quota::read(agent));
        match quota {
            None => println!(
                "[{name}]: WARNING fallback_agent = \"{fallback}\" has no effect: the quota of \
                 {agent} cannot be looked up, only that of codex"
            ),
            Some(Err(why)) => {
                match quota::recorded_shortage(recorded.as_ref(), agent, Timestamp::now()) {
                    Some(shortage) => println!(
                        "[{name}]: the next Reviewer is the fallback {fallback}, because {}",
                        shortage.message()
                    ),
                    None => println!(
                        "[{name}]: WARNING the next Reviewer is {agent}, whatever is left of its \
                         quota, and not the fallback {fallback}: {why}"
                    ),
                }
            }
            Some(Ok(quota)) => match quota.shortage(agent) {
                Some(shortage) => println!(
                    "[{name}]: the next Reviewer is the fallback {fallback}, because {}",
                    shortage.message()
                ),
                None => println!(
                    "[{name}]: OK (the next Reviewer is {agent}, which has enough of its quota \
                     left; the fallback is {fallback})"
                ),
            },
        }
    }
}

/// Point out overrides that apply to no board, for example after a typo.
fn report_unknown_boards(config: &config::Config) {
    // A database that cannot be read is reported on its own line.
    let Ok(boards) = Store::open_default_for_reading().and_then(|store| store.list_boards()) else {
        return;
    };
    let mut unknown: Vec<&String> = config
        .boards
        .keys()
        .filter(|slug| !boards.iter().any(|board| &board.slug == *slug))
        .collect();
    unknown.sort();
    for slug in unknown {
        println!("[boards.{slug}]: WARNING no board with this slug exists");
    }
}

/// Point out boards whose repository is not where it was. An archived one is done
/// with, so there the missing directory is no problem.
fn report_missing_repos(boards: &[Board]) {
    for board in boards.iter().filter(|board| board.archived_at.is_none()) {
        if let Some(path) = missing_repo(board) {
            let (slug, path) = (&board.slug, path.display());
            println!(
                "board {slug}: WARNING {path} no longer exists; if the repository has moved, \
                 run `herdr-scrum item list --sprint current` where it is now, \
                 otherwise `herdr-scrum boards archive {slug}`"
            );
        }
    }
}

fn report_dor(dor: &config::DorConfig) {
    if !dor.is_active() {
        println!("definition of ready: not configured");
        return;
    }
    let mut rules = Vec::new();
    if dor.require_acceptance {
        rules.push("acceptance".to_string());
    }
    if dor.require_points {
        rules.push("points".to_string());
    }
    if dor.require_description {
        rules.push("description".to_string());
    }
    if dor.require_dependencies_done {
        rules.push("dependencies done".to_string());
    }
    if let Some(max) = dor.max_points {
        rules.push(format!("<= {max} points"));
    }
    println!(
        "[dor]: OK ({}; enforce = {})",
        rules.join(", "),
        dor.enforce.as_str()
    );
}

/// Say how long commands that agents run in the background are waited for, when it is not the
/// default.
fn report_agent_tests(config: &config::Config) {
    if !config.agent_tests.is_set() {
        return;
    }
    println!(
        "[agent_tests]: max_mins = {}",
        config.agent_tests.max_mins()
    );
}

/// Validate `[facilitator]` and its board overrides; hint how to turn it on.
fn report_facilitator(config: &config::Config) {
    let mut sections = vec![("facilitator".to_string(), &config.facilitator)];
    let mut overrides: Vec<_> = config
        .boards
        .iter()
        .filter_map(|(slug, overrides)| overrides.facilitator.as_ref().map(|f| (slug, f)))
        .collect();
    overrides.sort_by(|left, right| left.0.cmp(right.0));
    for (slug, facilitator) in overrides {
        sections.push((format!("boards.{slug}.facilitator"), facilitator));
    }
    for (name, section) in &sections {
        let problems = section.problems();
        if !problems.is_empty() {
            println!("[{name}]: WARNING {}", problems.join("; "));
        }
    }

    let global = config.facilitator_for("");
    let mut enabled_boards: Vec<&String> = config
        .boards
        .iter()
        .filter(|(slug, _)| config.facilitator_for(slug).enabled)
        .map(|(slug, _)| slug)
        .collect();
    enabled_boards.sort_unstable();
    if !config.facilitator_in_use() {
        println!(
            "facilitator: off (set `[facilitator] enabled = true` and run \
             `herdr-scrum watch install` to get escalations, a daily standup \
             digest and Sprint event reminders)"
        );
        return;
    }
    let standup = |settings: &config::FacilitatorSettings| {
        settings
            .standup_at
            .map(|at| format!("standup at {}", at.strftime("%H:%M")))
            .unwrap_or_else(|| "no standup digest".to_string())
    };
    let aging = |settings: &config::FacilitatorSettings| match settings.aging_after {
        Some(after) => format!("aging after {}h", after.as_hours()),
        None => "no aging reminder".to_string(),
    };
    let refine = |settings: &config::FacilitatorSettings| match settings.refine_below {
        0 => "no refinement reminder".to_string(),
        below => format!("refine when fewer than {below} items can start"),
    };
    let summary = |settings: &config::FacilitatorSettings| {
        format!(
            "{}; waiting for approval after {}m; impediments after {}h; {}; {}",
            standup(settings),
            settings.approval_after.as_mins(),
            settings.impediment_after.as_hours(),
            aging(settings),
            refine(settings),
        )
    };
    if global.enabled {
        println!("facilitator: on ({})", summary(&global));
        let mut differing: Vec<&String> = config
            .boards
            .iter()
            .filter(|(slug, _)| config.facilitator_for(slug) != global)
            .map(|(slug, _)| slug)
            .collect();
        differing.sort_unstable();
        for slug in differing {
            let settings = config.facilitator_for(slug);
            let mut differences = Vec::new();
            if settings.enabled != global.enabled {
                differences.push(if settings.enabled { "on" } else { "off" }.to_string());
            }
            if settings.standup_at != global.standup_at {
                differences.push(standup(&settings));
            }
            if settings.approval_after != global.approval_after {
                differences.push(format!(
                    "waiting for approval after {}m",
                    settings.approval_after.as_mins()
                ));
            }
            if settings.impediment_after != global.impediment_after {
                differences.push(format!(
                    "impediments after {}h",
                    settings.impediment_after.as_hours()
                ));
            }
            if settings.aging_after != global.aging_after {
                differences.push(aging(&settings));
            }
            if settings.refine_below != global.refine_below {
                differences.push(refine(&settings));
            }
            println!("facilitator: {slug} differs: {}", differences.join("; "));
        }
    } else {
        for slug in enabled_boards {
            let settings = config.facilitator_for(slug);
            println!("facilitator: on for {slug} ({})", summary(&settings));
        }
    }
}

/// Warn about boards that have the Facilitator on while no `sync --watch` runs
/// it either. Without this, the user would wait for reminders in vain.
fn report_idle_facilitator(config: &config::Config) {
    if !config.facilitator_in_use() {
        return;
    }
    // A database that cannot be read is reported on its own line.
    let Ok((store, boards)) = Store::open_default_for_reading().and_then(|store| {
        let boards = store.list_boards()?;
        Ok((store, boards))
    }) else {
        return;
    };
    let is_idle =
        |board: &&Board| config.facilitator_for(&board.slug).enabled && !has_watcher(&store, board);
    let idle: Vec<&str> = boards
        .iter()
        .filter(is_idle)
        .map(|board| board.slug.as_str())
        .collect();
    if !idle.is_empty() {
        println!(
            "[facilitator]: WARNING it is on for {}, but nothing runs it; \
             run `herdr-scrum watch install`",
            idle.join(", ")
        );
    }
}

#[cfg(test)]
mod tests {
    // What `is_older` parses is tested with `git_version`.
}
