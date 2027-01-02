//! The documentation: its links lead somewhere, and both languages have the same pages.
//!
//! Only links within the repository are checked, so that no test needs the network.

use std::collections::{BTreeMap, BTreeSet};
use std::fs;
use std::os::unix::fs::{PermissionsExt, symlink};
use std::path::{Path, PathBuf};

use crate::common::start;

/// How a document that is also read outside of the repository, such as the Agent Skill,
/// links to a file in it.
const ON_GITHUB: &str = "https://github.com/maybewaityou/herdr-scrum/blob/main/";
const CHINESE: &str = ".zh-CN.md";

fn repository() -> &'static Path {
    Path::new(env!("CARGO_MANIFEST_DIR"))
}

/// What a heading has below it, up to the next one.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
struct Contents {
    level: usize,
    code_blocks: usize,
    table_rows: usize,
    list_items: usize,
}

#[derive(Debug, Default)]
struct Page {
    sections: Vec<(String, Contents)>,
    anchors: BTreeSet<String>,
    /// The line and the target of each link.
    links: Vec<(usize, String)>,
    /// The line and the name of each `[text][name]` without a `[name]: target`.
    undefined: Vec<(usize, String)>,
}

impl Page {
    fn parse(text: &str) -> Self {
        let mut page = Self::default();
        let mut prose = String::new();
        let mut in_code = false;
        for line in text.lines() {
            let bare = line.trim_start();
            let is_fence = bare.starts_with("```");
            if is_fence {
                in_code = !in_code;
            }
            if is_fence || in_code {
                if let (true, true, Some((_, contents))) =
                    (is_fence, in_code, page.sections.last_mut())
                {
                    contents.code_blocks += 1;
                }
            } else if let Some((level, title)) = heading(line) {
                page.add_heading(level, title);
                prose.push_str(line);
            } else {
                if let Some((_, contents)) = page.sections.last_mut() {
                    contents.table_rows += usize::from(bare.starts_with('|'));
                    contents.list_items += usize::from(is_list_item(bare));
                }
                prose.push_str(line);
            }
            prose.push('\n');
        }
        page.find_links(&without_code_spans(&prose));
        page
    }

    fn add_heading(&mut self, level: usize, title: &str) {
        let anchor = anchor(title);
        let free = (0..)
            .map(|n| match n {
                0 => anchor.clone(),
                n => format!("{anchor}-{n}"),
            })
            .find(|anchor| !self.anchors.contains(anchor))
            .expect("some number is free");
        self.anchors.insert(free);
        let contents = Contents {
            level,
            ..Contents::default()
        };
        self.sections.push((title.to_string(), contents));
    }

    fn find_links(&mut self, prose: &str) {
        let line_of = |at: usize| prose[..at].matches('\n').count() + 1;
        for (at, _) in prose.match_indices("](") {
            if let Some((target, _)) = prose[at + 2..].split_once(')') {
                self.links.push((line_of(at), target.trim().to_string()));
            }
        }
        let mut defined = BTreeSet::new();
        for (number, line) in prose.lines().enumerate() {
            if let Some((name, target)) = line
                .strip_prefix('[')
                .and_then(|rest| rest.split_once("]: "))
            {
                defined.insert(name);
                self.links.push((number + 1, target.trim().to_string()));
            }
        }
        for (at, _) in prose.match_indices("][") {
            if let Some((name, _)) = prose[at + 2..].split_once(']')
                && !defined.contains(name)
            {
                self.undefined.push((line_of(at), name.to_string()));
            }
        }
        for (at, start) in prose.match_indices("<a id=\"") {
            if let Some((id, _)) = prose[at + start.len()..].split_once('"') {
                self.anchors.insert(id.to_string());
            }
        }
    }
}

fn heading(line: &str) -> Option<(usize, &str)> {
    let title = line.trim_start_matches('#');
    let level = line.len() - title.len();
    ((1..=6).contains(&level) && title.starts_with(' ')).then(|| (level, title.trim()))
}

fn is_list_item(line: &str) -> bool {
    let after_number = line.trim_start_matches(|c: char| c.is_ascii_digit());
    line.starts_with("- ")
        || line.starts_with("* ")
        || (after_number.len() < line.len() && after_number.starts_with(". "))
}

/// The anchor that GitHub gives a heading.
fn anchor(title: &str) -> String {
    title
        .to_lowercase()
        .chars()
        .filter(|c| c.is_alphanumeric() || matches!(c, ' ' | '-' | '_'))
        .map(|c| if c == ' ' { '-' } else { c })
        .collect()
}

/// `text` with blanks for what is between backticks, because a link in there is none. A
/// span ends within its paragraph.
fn without_code_spans(text: &str) -> String {
    let mut out = String::with_capacity(text.len());
    let mut rest = text;
    while let Some(start) = rest.find('`') {
        let (before, span) = rest.split_at(start);
        out.push_str(before);
        let ticks = span.len() - span.trim_start_matches('`').len();
        let (open, inner) = span.split_at(ticks);
        let paragraph = &inner[..inner.find("\n\n").unwrap_or(inner.len())];
        rest = match paragraph.find(open) {
            Some(length) => {
                let blanks = inner[..length]
                    .chars()
                    .map(|c| if c == '\n' { '\n' } else { ' ' });
                out.extend(blanks);
                &inner[length + ticks..]
            }
            None => inner,
        };
    }
    out + rest
}

/// Every Markdown file below `directory`, apart from build output and hidden directories.
fn pages(directory: &Path) -> BTreeMap<PathBuf, Page> {
    let mut found = BTreeMap::new();
    for entry in fs::read_dir(directory).expect("directory") {
        let path = entry.expect("entry").path();
        let name = path.file_name().unwrap().to_string_lossy().into_owned();
        if path.is_dir() {
            if !name.starts_with('.') && name != "target" {
                found.extend(pages(&path));
            }
        } else if name.ends_with(".md") {
            let text = fs::read_to_string(&path).expect("page");
            found.insert(path, Page::parse(&text));
        }
    }
    found
}

/// Why `target`, a link on the page at `from`, leads nowhere.
fn problem(
    root: &Path,
    pages: &BTreeMap<PathBuf, Page>,
    from: &Path,
    target: &str,
) -> Option<String> {
    let (base, target) = match target.strip_prefix(ON_GITHUB) {
        Some(path) => (root, path),
        None if target.contains("://") => return None,
        None => (from.parent().expect("directory"), target),
    };
    let (path, anchor) = target.split_once('#').unwrap_or((target, ""));
    let file = if path.is_empty() {
        from.to_path_buf()
    } else {
        match fs::canonicalize(base.join(path)) {
            Ok(file) if file.starts_with(root) => file,
            _ => return Some(format!("{path} does not exist")),
        }
    };
    let has_anchor = pages
        .get(&file)
        .is_none_or(|page| anchor.is_empty() || page.anchors.contains(anchor));
    (!has_anchor).then(|| {
        let file = file.strip_prefix(root).unwrap_or(&file).display();
        format!("{file} has no heading #{anchor}")
    })
}

/// All links below `root` that lead nowhere, as `file:line: why`.
fn broken_links(root: &Path) -> Vec<String> {
    let root = &fs::canonicalize(root).expect("root");
    let pages = pages(root);
    let mut broken = Vec::new();
    for (path, page) in &pages {
        let name = path.strip_prefix(root).unwrap().display();
        for (line, target) in &page.links {
            if let Some(why) = problem(root, &pages, path, target) {
                broken.push(format!("{name}:{line}: {why}"));
            }
        }
        for (line, link) in &page.undefined {
            broken.push(format!("{name}:{line}: [{link}] is not defined"));
        }
    }
    broken
}

#[test]
fn every_link_in_the_documentation_leads_somewhere() {
    let broken = broken_links(repository());

    assert!(broken.is_empty(), "\n{}\n", broken.join("\n"));
}

#[test]
fn a_link_that_leads_nowhere_is_found() {
    let temp = tempfile::tempdir().expect("tempdir");
    let write = |name: &str, text: &str| fs::write(temp.path().join(name), text).expect(name);
    fs::create_dir(temp.path().join("docs")).expect("docs");
    write(
        "docs/other.zh-CN.md",
        "# 完成定义(Definition of Done)\n\n## `PATH` 与 setup\n\n## Twice\n\n## Twice\n",
    );
    write(
        "good.md",
        &format!(
            "# Good\n\n- <a id=\"here\"></a>[a](#good), [`b`](#here) and [c\nd](docs)\n\
             [e](docs/other.zh-CN.md#完成定义definition-of-done)\n\
             [f]({ON_GITHUB}docs/other.zh-CN.md#path-与-setup) [g](docs/other.zh-CN.md#twice-1)\n\
             `[no](link)` [h](https://example.com/#x) [i][site]\n\n\
             ```\n[no](link)\n# No heading\n```\n\n[site]: https://example.com\n"
        ),
    );
    assert_eq!(broken_links(temp.path()), Vec::<String>::new());

    write(
        "bad.md",
        &format!(
            "# Bad\n\n[a](gone.md)\n[b](#no-heading) [c](docs/other.zh-CN.md#thrice)\n\
             [d]({ON_GITHUB}gone.md) [e][nobody]\n\n```\n# No heading\n```\n\n[f]: docs/gone.md\n"
        ),
    );
    assert_eq!(
        broken_links(temp.path()),
        [
            "bad.md:3: gone.md does not exist",
            "bad.md:4: bad.md has no heading #no-heading",
            "bad.md:4: docs/other.zh-CN.md has no heading #thrice",
            "bad.md:5: gone.md does not exist",
            "bad.md:11: docs/gone.md does not exist",
            "bad.md:5: [nobody] is not defined",
        ]
    );
}

/// The English and the Chinese path of each page that exists in both languages.
fn translated() -> Vec<(PathBuf, PathBuf)> {
    pages(repository())
        .into_keys()
        .filter_map(|chinese| {
            let english =
                PathBuf::from(chinese.to_str()?.strip_suffix(CHINESE)?.to_owned() + ".md");
            english.exists().then_some((english, chinese))
        })
        .collect()
}

#[test]
fn a_page_has_the_same_structure_in_both_languages() {
    let pages = pages(repository());
    let translated = translated();
    assert!(translated.len() > 1, "{translated:?}");

    for (english, chinese) in translated {
        let (page, translation) = (&pages[&english], &pages[&chinese]);
        for (section, translated) in page.sections.iter().zip(&translation.sections) {
            assert_eq!(
                section.1,
                translated.1,
                "“{}” in {} and “{}” in Chinese",
                section.0,
                english.display(),
                translated.0
            );
        }
        assert_eq!(
            page.sections.len(),
            translation.sections.len(),
            "number of headings in {}",
            english.display()
        );
    }
}

/// So that a reader finds each page with one click, and whoever changes something knows
/// that it exists.
#[test]
fn the_readme_and_the_guide_for_agents_name_every_page() {
    let root = repository();
    let guide = fs::read_to_string(root.join("AGENTS.md")).expect("AGENTS.md");
    let linked = |readme: &str| -> BTreeSet<PathBuf> {
        Page::parse(&fs::read_to_string(root.join(readme)).expect(readme))
            .links
            .iter()
            .filter_map(|(_, target)| target.split('#').next())
            .filter(|path| path.starts_with("docs/"))
            .map(|path| root.join(path))
            .collect()
    };
    let (english, chinese): (BTreeSet<_>, BTreeSet<_>) = translated()
        .into_iter()
        .filter(|(english, _)| english.starts_with(root.join("docs")))
        .unzip();

    assert_eq!(linked("README.md"), english);
    assert_eq!(linked("README.zh-CN.md"), chinese);
    for page in english {
        let name = page.strip_prefix(root).unwrap().display().to_string();
        assert!(
            guide.contains(&format!("`{name}`")),
            "AGENTS.md lacks {name}"
        );
    }
}

/// The commands of `docs/updating.md` for going back: the one that puts a backup in place
/// of the database, and the one that puts back what a failed run moved. A reader gets the
/// same ones in both languages.
fn commands_for_going_back() -> (String, String) {
    let [english, chinese] = ["updating.md", "updating.zh-CN.md"].map(|page| {
        let text = fs::read_to_string(repository().join("docs").join(page)).expect(page);
        let blocks: Vec<&str> = text
            .split("```")
            .filter_map(|block| block.strip_prefix("bash\n"))
            .collect();
        let going_back = blocks
            .iter()
            .find(|block| block.contains("backup="))
            .expect(page);
        let recovering = blocks
            .iter()
            .find(|block| block.contains("rmdir \"$upgraded\""))
            .expect(page);
        (going_back.to_string(), recovering.to_string())
    });
    assert_eq!(english.0, chinese.0);
    assert_eq!(english.1, chinese.1);
    english
}

/// What the files of the database in `directory` hold, in the order of their names.
fn database(directory: &Path) -> Vec<String> {
    ["scrum.db", "scrum.db-shm", "scrum.db-wal"]
        .iter()
        .filter_map(|name| fs::read_to_string(directory.join(name)).ok())
        .collect()
}

/// The directories in `directory`, in the order of their names.
fn directories(directory: &Path) -> Vec<PathBuf> {
    let mut paths: Vec<PathBuf> = fs::read_dir(directory)
        .expect("directory")
        .map(|entry| entry.expect("entry").path())
        .filter(|path| path.is_dir())
        .collect();
    paths.sort();
    paths
}

/// What was changed since the upgrade is only in the upgraded database.
#[test]
fn going_back_to_an_older_version_never_loses_the_upgraded_database() {
    let (command, _) = commands_for_going_back();
    let home = tempfile::tempdir().expect("tempdir");
    let state = home
        .path()
        .join(".local/state/herdr/plugins/maybewaityou.scrum");
    let failing = home.path().join("failing");
    for directory in [&state, &failing] {
        fs::create_dir_all(directory).expect("directory");
    }
    let fails = home.path().join("fails");
    fs::write(&fails, "#!/bin/sh\nexit 1\n").expect("a program that fails");
    fs::set_permissions(&fails, fs::Permissions::from_mode(0o755)).expect("executable");

    let path = format!("{}:{}", failing.display(), std::env::var("PATH").unwrap());
    let succeeds_with = |command: &str| {
        start("/bin/bash")
            .args(["-c", command])
            .env("HOME", home.path())
            .env("PATH", &path)
            .output()
            .expect("run the command")
            .status
            .success()
    };
    let succeeds = || succeeds_with(&command);
    let upgrade = |content: &str| {
        for name in ["scrum.db", "scrum.db-shm", "scrum.db-wal"] {
            fs::write(state.join(name), format!("{content} {name}")).expect(name);
        }
        database(&state)
    };
    let kept = || -> BTreeSet<Vec<String>> {
        fs::read_dir(&state)
            .expect("state")
            .map(|entry| entry.expect("entry").path())
            .filter(|path| path.is_dir())
            .map(|directory| database(&directory))
            .filter(|files| !files.is_empty())
            .collect()
    };

    let first = upgrade("first");
    assert!(!succeeds(), "without the backup");
    assert_eq!(database(&state), first, "without the backup");

    let (_, rest) = command.split_once("backup=").expect("the name");
    let backup = rest.split_whitespace().next().unwrap();
    fs::write(state.join(backup), "backup").expect("backup");
    for program in ["ls", "mktemp", "mv"] {
        symlink(&fails, failing.join(program)).expect(program);
        assert!(!succeeds(), "{program} fails");
        assert_eq!(database(&state), first, "{program} fails");
        fs::remove_file(failing.join(program)).expect(program);
    }

    // Somebody has gone back before, with what this page said then.
    let earlier = state.join("upgraded");
    fs::create_dir(&earlier).expect("upgraded");
    fs::write(earlier.join("scrum.db"), "earlier").expect("earlier");
    let earlier = vec!["earlier".to_string()];

    assert!(succeeds());
    assert_eq!(database(&state), ["backup"]);
    assert_eq!(kept(), [earlier.clone(), first.clone()].into());

    let second = upgrade("second");
    assert!(succeeds(), "once more");
    assert_eq!(database(&state), ["backup"]);
    assert_eq!(
        kept(),
        [earlier.clone(), first.clone(), second.clone()].into()
    );

    // A backup renamed so that it starts with `scrum.db` is not moved with the database.
    fs::rename(state.join(backup), state.join("scrum.db.bak")).expect("rename the backup");
    let third = upgrade("third");
    let renamed = command.replace(backup, "scrum.db.bak");
    assert!(succeeds_with(&renamed), "with the backup renamed");
    assert_eq!(database(&state), ["backup"]);
    assert_eq!(
        fs::read_to_string(state.join("scrum.db.bak")).expect("the renamed backup"),
        "backup"
    );
    assert_eq!(
        kept(),
        [
            earlier.clone(),
            first.clone(),
            second.clone(),
            third.clone()
        ]
        .into()
    );

    // The upgraded database may have no `-wal` or `-shm` file.
    fs::rename(state.join("scrum.db.bak"), state.join(backup)).expect("rename the backup back");
    fs::write(state.join("scrum.db"), "fourth scrum.db").expect("scrum.db");
    assert_eq!(database(&state), ["fourth scrum.db"], "only the database");
    let fourth = vec!["fourth scrum.db".to_string()];
    assert!(succeeds(), "without the companions");
    assert_eq!(database(&state), ["backup"]);
    assert_eq!(kept(), [earlier, first, second, third, fourth].into());
}

/// Each step of the command that goes back can fail, and the page says how to put back
/// what the failed run moved before running it again. Run in bash, and in zsh where it is
/// installed.
#[test]
fn going_back_after_a_failed_step_leaves_the_upgraded_database_in_one_directory() {
    let (command, recovering) = commands_for_going_back();
    let (_, rest) = command.split_once("backup=").expect("the name");
    let backup = rest.split_whitespace().next().unwrap().to_string();
    let shells: Vec<&str> = ["bash", "zsh"]
        .into_iter()
        .filter(|shell| {
            start(*shell)
                .args(["-c", ":"])
                .stdout(std::process::Stdio::null())
                .stderr(std::process::Stdio::null())
                .status()
                .is_ok_and(|status| status.success())
        })
        .collect();
    assert!(shells.contains(&"bash"), "the test needs bash");

    for shell in shells {
        for step in [
            "ls",
            "mktemp",
            "scrum.db-wal",
            "scrum.db-shm",
            "scrum.db",
            "cp",
        ] {
            let home = tempfile::tempdir().expect("tempdir");
            let state = home
                .path()
                .join(".local/state/herdr/plugins/maybewaityou.scrum");
            let failing = home.path().join("failing");
            for directory in [&state, &failing] {
                fs::create_dir_all(directory).expect("directory");
            }
            for name in ["scrum.db", "scrum.db-shm", "scrum.db-wal"] {
                fs::write(state.join(name), format!("upgraded {name}")).expect(name);
            }
            let expected = database(&state);
            fs::write(state.join(&backup), "backup").expect("backup");

            let always_fails = home.path().join("always-fails");
            fs::write(&always_fails, "#!/bin/sh\nexit 1\n").expect("a program that fails");
            fs::set_permissions(&always_fails, fs::Permissions::from_mode(0o755))
                .expect("executable");
            let injected = if step == "ls" || step == "mktemp" {
                let link = failing.join(step);
                symlink(&always_fails, &link).expect(step);
                link
            } else {
                let program = if step == "cp" { "cp" } else { "mv" };
                let fail_on = if step == "cp" { backup.as_str() } else { step };
                let action = if step == "cp" {
                    "printf partial > \"$2\"; exit 1"
                } else {
                    "exit 1"
                };
                let script = format!(
                    "#!/bin/sh\n\
                     if [ \"$1\" = \"{fail_on}\" ]; then\n  {action}\nfi\n\
                     PATH=\"${{PATH#*:}}\"\nexport PATH\nexec {program} \"$@\"\n"
                );
                let path = failing.join(program);
                fs::write(&path, script).expect("the failing program");
                fs::set_permissions(&path, fs::Permissions::from_mode(0o755)).expect("executable");
                path
            };

            let path = format!("{}:{}", failing.display(), std::env::var("PATH").unwrap());
            let runs_with = |script: &str| {
                start(shell)
                    .args(["-c", script])
                    .env("HOME", home.path())
                    .env("PATH", &path)
                    .output()
                    .expect("run the command")
            };

            let failed = runs_with(&command);
            assert!(!failed.status.success(), "{shell}: {step} fails");
            fs::remove_file(&injected).expect("remove the failure");
            if step == "ls" || step == "mktemp" {
                assert_eq!(
                    database(&state),
                    expected,
                    "{shell}: {step} before the first move"
                );
            } else {
                if step == "cp" {
                    assert_eq!(
                        database(&state),
                        ["partial"],
                        "{shell}: {step} left a partial copy"
                    );
                }
                let recovered = runs_with(&recovering);
                assert!(
                    recovered.status.success(),
                    "{shell}: recovering from {step}: {}",
                    String::from_utf8_lossy(&recovered.stderr)
                );
                assert_eq!(
                    database(&state),
                    expected,
                    "{shell}: after recovering from {step}"
                );
            }
            assert!(
                directories(&state).is_empty(),
                "{shell}: {step} left an upgraded directory"
            );

            let again = runs_with(&command);
            assert!(
                again.status.success(),
                "{shell}: running again after {step}: {}",
                String::from_utf8_lossy(&again.stderr)
            );
            assert_eq!(database(&state), ["backup"], "{shell}: after {step}");
            let upgraded = directories(&state);
            assert_eq!(
                upgraded.len(),
                1,
                "{shell}: one upgraded directory after {step}"
            );
            assert_eq!(
                database(&upgraded[0]),
                expected,
                "{shell}: complete after {step}"
            );
        }
    }
}
