//! The documentation: its links lead somewhere, and both languages have the same pages.
//!
//! Only links within the repository are checked, so that no test needs the network.

use std::collections::{BTreeMap, BTreeSet};
use std::fs;
use std::path::{Path, PathBuf};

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
