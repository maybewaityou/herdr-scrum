//! Finding the installed skills for writing requirements, whose way of working the planner follows.

use std::collections::HashMap;
use std::path::{Path, PathBuf};

use crate::config::SkillsMode;

/// The requirements-workflow skill sets the planner knows how to adopt.
///
/// Detection order is also priority order: when both are installed, Matt
/// Pocock's set wins, matching the documented behaviour.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SkillSet {
    MattPocock,
    Superpowers,
}

impl SkillSet {
    pub fn label(self) -> &'static str {
        match self {
            Self::MattPocock => "Matt Pocock skills",
            Self::Superpowers => "Superpowers skills",
        }
    }

    /// Marker skills that identify an installation of this set.
    fn markers(self) -> &'static [&'static str] {
        match self {
            Self::MattPocock => &["to-spec", "ask-matt", "setup-matt-pocock-skills"],
            Self::Superpowers => &["using-superpowers"],
        }
    }

    fn fallback_instructions(self) -> &'static str {
        match self {
            Self::MattPocock => {
                "Interview the user in rounds. Ask only questions whose prerequisites are settled, number them, and recommend an answer for each. When the frontier is empty, write a spec with: Problem Statement, Solution, User Stories, Implementation Decisions, Testing Decisions, Out of Scope, Further Notes."
            }
            Self::Superpowers => {
                "Ask one question at a time about what the user wants and why. Look for context already available instead of asking for it. When the user approves the approach, write a design document covering intent, goals, non-goals, constraints, the approaches considered, the decisions made, and what is left to the builder."
            }
        }
    }
}

/// A detected installation: the set plus every skill directory that belongs to
/// it, keyed by skill name. Directories point at a folder containing `SKILL.md`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct InstalledSkills {
    pub set: SkillSet,
    pub skills: Vec<(String, PathBuf)>,
}

impl InstalledSkills {
    pub fn dir(&self, name: &str) -> Option<&Path> {
        self.skills
            .iter()
            .find(|(skill, _)| skill == name)
            .map(|(_, path)| path.as_path())
    }

    fn has(&self, name: &str) -> bool {
        self.dir(name).is_some()
    }

    /// The skills whose instructions should shape the requirements chat.
    fn workflow_skills(&self) -> Vec<&'static str> {
        match self.set {
            SkillSet::MattPocock => {
                let mut names = vec!["to-spec"];
                if self.has("grilling") {
                    names.push("grilling");
                } else if self.has("grill-me") {
                    names.push("grill-me");
                }
                names
            }
            SkillSet::Superpowers => vec!["brainstorming"],
        }
    }
}

/// The instructions pulled from the installed set, ready to embed in the
/// planner's system prompt.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SkillWorkflow {
    pub set: SkillSet,
    pub instructions: String,
}

/// Detect the highest-priority installed requirements workflow.
///
/// Reads `$CLAUDE_CONFIG_DIR` when set (Claude Code's config root), otherwise
/// `$HOME/.claude`, and always checks `$HOME/.agents/skills`.
pub fn detect_workflow(mode: SkillsMode) -> Option<SkillWorkflow> {
    if mode == SkillsMode::Off {
        return None;
    }
    let home = home_dir()?;
    let claude_dir = std::env::var_os("CLAUDE_CONFIG_DIR")
        .map(PathBuf::from)
        .unwrap_or_else(|| home.join(".claude"));
    let installed = select(mode, detect_all_in(&home, &claude_dir));
    installed.as_ref().map(load_workflow)
}

/// Detect every supported set under an explicit home and Claude config root.
/// Matt Pocock is listed first, so `select(.., Auto)` prefers it.
pub fn detect_all_in(home: &Path, claude_dir: &Path) -> Vec<InstalledSkills> {
    let discovered = discover_skills(home, claude_dir);
    let mut sets = Vec::new();

    let matt = collect_set(SkillSet::MattPocock, &discovered);
    if let Some(set) = matt {
        sets.push(set);
    }
    let superpowers = collect_set(SkillSet::Superpowers, &discovered);
    if let Some(set) = superpowers {
        sets.push(set);
    }
    sets
}

/// Choose one set from an already-detected list, honouring an explicit mode.
/// Explicit modes fall back to nothing when that set is absent.
pub fn select(mode: SkillsMode, sets: Vec<InstalledSkills>) -> Option<InstalledSkills> {
    match mode {
        SkillsMode::Off => None,
        SkillsMode::Auto => sets.into_iter().next(),
        SkillsMode::MattPocock => sets.into_iter().find(|set| set.set == SkillSet::MattPocock),
        SkillsMode::Superpowers => sets
            .into_iter()
            .find(|set| set.set == SkillSet::Superpowers),
    }
}

fn collect_set(set: SkillSet, discovered: &[(String, PathBuf)]) -> Option<InstalledSkills> {
    let has = |name: &str| discovered.iter().any(|(found, _)| found == name);
    let identified = match set {
        SkillSet::MattPocock => set.markers().iter().any(|marker| has(marker)),
        // `using-superpowers` is the plugin's router skill. Some manual
        // installs strip it, so accept the two core workflow skills instead.
        SkillSet::Superpowers => {
            has("using-superpowers") || (has("brainstorming") && has("writing-plans"))
        }
    };
    if !identified {
        return None;
    }

    let mut skills: Vec<(String, PathBuf)> = discovered
        .iter()
        .filter(|(name, _)| set.markers().iter().any(|marker| marker == name))
        .cloned()
        .collect();
    // Include the workflow skills even when they are not identifiers (for
    // example `grilling`), so `load_workflow` can read their bodies.
    for name in workflow_candidates(set) {
        if skills.iter().any(|(existing, _)| existing == name) {
            continue;
        }
        if let Some((_, path)) = discovered.iter().find(|(found, _)| found == name) {
            skills.push((name.to_string(), path.clone()));
        }
    }
    Some(InstalledSkills { set, skills })
}

fn workflow_candidates(set: SkillSet) -> &'static [&'static str] {
    match set {
        SkillSet::MattPocock => &["to-spec", "grilling", "grill-me"],
        SkillSet::Superpowers => &["brainstorming", "writing-plans"],
    }
}

/// Read the workflow skill bodies. Falls back to a compact built-in summary
/// when the files are missing or unreadable.
pub fn load_workflow(installed: &InstalledSkills) -> SkillWorkflow {
    let mut parts = Vec::new();
    for name in installed.workflow_skills() {
        let Some(dir) = installed.dir(name) else {
            continue;
        };
        let Ok(text) = std::fs::read_to_string(dir.join("SKILL.md")) else {
            continue;
        };
        let text = text.trim();
        if !text.is_empty() {
            parts.push(format!("### Skill: {name}\n\n{text}"));
        }
    }
    if parts.is_empty() {
        parts.push(installed.set.fallback_instructions().to_string());
    }
    SkillWorkflow {
        set: installed.set,
        instructions: parts.join("\n\n---\n\n"),
    }
}

/// Gather every skill directory reachable from the standard installation
/// locations. Skills are directories containing `SKILL.md`; names are unique,
/// first discovery wins.
fn discover_skills(home: &Path, claude_dir: &Path) -> Vec<(String, PathBuf)> {
    let mut found: Vec<(String, PathBuf)> = Vec::new();

    for root in [claude_dir.join("skills"), home.join(".agents/skills")] {
        scan(&root, 2, &mut found);
    }

    for install in installed_plugin_paths(claude_dir) {
        scan(&install.join("skills"), 4, &mut found);
        for path in declared_skill_paths(&install) {
            scan(&path, 4, &mut found);
        }
    }

    found
}

fn installed_plugin_paths(claude_dir: &Path) -> Vec<PathBuf> {
    #[derive(serde::Deserialize)]
    struct Registry {
        #[serde(default)]
        plugins: HashMap<String, Vec<Entry>>,
    }
    #[derive(serde::Deserialize)]
    struct Entry {
        #[serde(default, alias = "installPath")]
        install_path: Option<String>,
    }

    let path = claude_dir.join("plugins/installed_plugins.json");
    let Ok(raw) = std::fs::read_to_string(path) else {
        return Vec::new();
    };
    let Ok(registry) = serde_json::from_str::<Registry>(&raw) else {
        return Vec::new();
    };
    let mut installs: Vec<PathBuf> = registry
        .plugins
        .values()
        .flatten()
        .filter_map(|entry| entry.install_path.as_deref())
        .map(PathBuf::from)
        .filter(|path| path.is_dir())
        .collect();
    installs.sort();
    installs.dedup();
    installs
}

/// Plugins may list their skills explicitly in `.claude-plugin/plugin.json`, as one path or a
/// list of paths.
fn declared_skill_paths(install: &Path) -> Vec<PathBuf> {
    #[derive(serde::Deserialize)]
    #[serde(untagged)]
    enum SkillPaths {
        One(String),
        Many(Vec<String>),
    }

    #[derive(serde::Deserialize)]
    struct Manifest {
        #[serde(default)]
        skills: Option<SkillPaths>,
    }

    let path = install.join(".claude-plugin/plugin.json");
    let Ok(raw) = std::fs::read_to_string(path) else {
        return Vec::new();
    };
    let Ok(manifest) = serde_json::from_str::<Manifest>(&raw) else {
        return Vec::new();
    };
    let paths = match manifest.skills {
        Some(SkillPaths::One(entry)) => vec![entry],
        Some(SkillPaths::Many(entries)) => entries,
        None => Vec::new(),
    };
    paths
        .into_iter()
        .map(|entry| install.join(entry.trim_start_matches("./")))
        .collect()
}

fn scan(dir: &Path, depth: usize, found: &mut Vec<(String, PathBuf)>) {
    if !dir.is_dir() {
        return;
    }
    if dir.join("SKILL.md").is_file() {
        push_skill(dir, found);
        // A skill may bundle subdirectories, but never nested skills.
        return;
    }
    if depth == 0 {
        return;
    }
    let Ok(entries) = std::fs::read_dir(dir) else {
        return;
    };
    for entry in entries.flatten() {
        let path = entry.path();
        if path.is_dir() {
            scan(&path, depth - 1, found);
        }
    }
}

fn push_skill(path: &Path, found: &mut Vec<(String, PathBuf)>) {
    if !path.join("SKILL.md").is_file() {
        return;
    }
    let Some(name) = path.file_name().and_then(|name| name.to_str()) else {
        return;
    };
    if found.iter().any(|(existing, _)| existing == name) {
        return;
    }
    found.push((name.to_string(), path.to_path_buf()));
}

fn home_dir() -> Option<PathBuf> {
    std::env::var_os("HOME")
        .or_else(|| std::env::var_os("USERPROFILE"))
        .map(PathBuf::from)
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::fs;

    fn write_skill(root: &Path, name: &str, body: &str) {
        let dir = root.join(name);
        fs::create_dir_all(&dir).unwrap();
        fs::write(dir.join("SKILL.md"), body).unwrap();
    }

    fn temp_home() -> tempfile::TempDir {
        tempfile::tempdir().unwrap()
    }

    #[test]
    fn detects_matt_pocock_from_personal_skills() {
        let home = temp_home();
        let claude = home.path().join(".claude");
        write_skill(&claude.join("skills"), "to-spec", "spec body");
        write_skill(&claude.join("skills"), "grilling", "grill body");

        let sets = detect_all_in(home.path(), &claude);
        assert_eq!(sets.len(), 1);
        assert_eq!(sets[0].set, SkillSet::MattPocock);
        assert!(sets[0].has("to-spec"));
    }

    #[test]
    fn detects_superpowers_from_an_installed_plugin() {
        let home = temp_home();
        let claude = home.path().join(".claude");
        let install = claude.join("plugins/cache/superpowers-marketplace/superpowers/7.0.2");
        write_skill(&install.join("skills"), "using-superpowers", "router");
        write_skill(&install.join("skills"), "brainstorming", "brainstorm body");
        fs::create_dir_all(claude.join("plugins")).unwrap();
        fs::write(
            claude.join("plugins/installed_plugins.json"),
            format!(
                r#"{{"plugins":{{"superpowers@market":[{{"installPath":"{}"}}]}}}}"#,
                install.display()
            ),
        )
        .unwrap();

        let sets = detect_all_in(home.path(), &claude);
        assert_eq!(sets.len(), 1);
        assert_eq!(sets[0].set, SkillSet::Superpowers);
    }

    #[test]
    fn prefers_matt_pocock_when_both_are_installed() {
        let home = temp_home();
        let claude = home.path().join(".claude");
        write_skill(&claude.join("skills"), "to-spec", "spec body");
        let install = claude.join("plugins/cache/superpowers-marketplace/superpowers/7.0.2");
        write_skill(&install.join("skills"), "using-superpowers", "router");
        fs::create_dir_all(claude.join("plugins")).unwrap();
        fs::write(
            claude.join("plugins/installed_plugins.json"),
            format!(
                r#"{{"plugins":{{"superpowers@market":[{{"installPath":"{}"}}]}}}}"#,
                install.display()
            ),
        )
        .unwrap();

        let sets = detect_all_in(home.path(), &claude);
        assert_eq!(sets.len(), 2);
        assert_eq!(sets[0].set, SkillSet::MattPocock);
        assert_eq!(
            select(SkillsMode::Auto, sets.clone()).unwrap().set,
            SkillSet::MattPocock
        );
        assert_eq!(
            select(SkillsMode::Superpowers, sets).unwrap().set,
            SkillSet::Superpowers
        );
    }

    #[test]
    fn explicit_mode_without_the_set_selects_nothing() {
        let home = temp_home();
        let claude = home.path().join(".claude");
        write_skill(&claude.join("skills"), "to-spec", "spec body");
        let sets = detect_all_in(home.path(), &claude);

        assert!(select(SkillsMode::Superpowers, sets).is_none());
        assert!(select(SkillsMode::Off, detect_all_in(home.path(), &claude)).is_none());
    }

    #[test]
    fn detects_a_plugin_whose_manifest_declares_its_skills_as_text() {
        let home = temp_home();
        let claude = home.path().join(".claude");
        let install = claude.join("plugins/cache/market/superpowers/7.0.2");
        // The skills are not in the usual `skills` directory but where the manifest says.
        write_skill(&install.join("workflows"), "using-superpowers", "router");
        write_skill(
            &install.join("workflows"),
            "brainstorming",
            "brainstorm body",
        );
        fs::create_dir_all(install.join(".claude-plugin")).unwrap();
        fs::write(
            install.join(".claude-plugin/plugin.json"),
            r#"{"name":"superpowers","skills":"./workflows"}"#,
        )
        .unwrap();
        fs::create_dir_all(claude.join("plugins")).unwrap();
        fs::write(
            claude.join("plugins/installed_plugins.json"),
            format!(
                r#"{{"plugins":{{"superpowers@market":[{{"installPath":"{}"}}]}}}}"#,
                install.display()
            ),
        )
        .unwrap();

        let sets = detect_all_in(home.path(), &claude);
        assert_eq!(sets.len(), 1);
        assert_eq!(sets[0].set, SkillSet::Superpowers);
        assert!(sets[0].has("using-superpowers"));
        assert!(
            load_workflow(&sets[0])
                .instructions
                .contains("brainstorm body")
        );
    }

    #[test]
    fn loads_the_workflow_bodies_and_falls_back_when_missing() {
        let home = temp_home();
        let claude = home.path().join(".claude");
        write_skill(&claude.join("skills"), "to-spec", "spec body");
        write_skill(&claude.join("skills"), "grilling", "grill body");

        let sets = detect_all_in(home.path(), &claude);
        let workflow = load_workflow(&sets[0]);
        assert_eq!(workflow.set, SkillSet::MattPocock);
        assert!(workflow.instructions.contains("spec body"));
        assert!(workflow.instructions.contains("grill body"));

        let bare = InstalledSkills {
            set: SkillSet::Superpowers,
            skills: vec![("using-superpowers".to_string(), home.path().to_path_buf())],
        };
        let workflow = load_workflow(&bare);
        assert!(workflow.instructions.contains("design document"));
    }
}
