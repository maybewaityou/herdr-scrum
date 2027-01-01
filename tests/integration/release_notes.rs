//! The notes of a GitHub release, which `scripts/release-notes.sh` takes from the changelog.

use std::fs;
use std::path::Path;
use std::process::Output;

use crate::common::with_git;

/// How many characters GitHub takes.
const LIMIT: usize = 125_000;

/// `scripts/release-notes.sh` in `repository`. On macOS, `/bin/bash` is the old one that the
/// script has to work with.
fn run(repository: &Path, tag: &str) -> Output {
    with_git("/bin/bash")
        .arg(repository.join("scripts/release-notes.sh"))
        .arg(tag)
        .output()
        .expect("run the script")
}

fn notes(repository: &Path, tag: &str) -> String {
    let output = run(repository, tag);
    assert!(output.status.success(), "{tag}: {output:?}");
    assert!(output.stderr.is_empty(), "{tag}: {output:?}");
    String::from_utf8(output.stdout).expect("UTF-8")
}

/// Why there are no notes for `tag`.
fn refusal(repository: &Path, tag: &str) -> String {
    let output = run(repository, tag);
    assert_eq!(output.status.code(), Some(1), "{tag}: {output:?}");
    assert!(output.stdout.is_empty(), "{tag}: half of the notes");
    String::from_utf8(output.stderr).expect("UTF-8")
}

/// A repository with the script and this changelog.
fn repository(changelog: &str) -> tempfile::TempDir {
    let root = tempfile::tempdir().expect("tempdir");
    let script = root.path().join("scripts/release-notes.sh");
    fs::create_dir_all(script.parent().unwrap()).expect("scripts");
    let original = Path::new(env!("CARGO_MANIFEST_DIR")).join("scripts/release-notes.sh");
    fs::copy(original, script).expect("copy the script");
    fs::write(root.path().join("CHANGELOG.md"), changelog).expect("changelog");
    root
}

#[test]
fn every_version_in_the_changelog_has_notes_that_github_takes() {
    let root = Path::new(env!("CARGO_MANIFEST_DIR"));
    let changelog = fs::read_to_string(root.join("CHANGELOG.md")).expect("changelog");
    let versions: Vec<_> = changelog
        .lines()
        .filter_map(|line| line.strip_prefix("## [")?.split(']').next())
        .filter(|version| *version != "Unreleased")
        .collect();
    assert!(
        versions.contains(&env!("CARGO_PKG_VERSION")),
        "no section for the version in Cargo.toml: {versions:?}"
    );

    for version in versions {
        let length = notes(root, &format!("v{version}")).chars().count();
        assert!(length < LIMIT, "{version}: {length} characters");
    }
}

#[test]
fn a_section_that_fits_is_printed_as_it_is() {
    // More bytes than the limit, but not more characters.
    let long = "看板".repeat(LIMIT / 4);
    let root = repository(&format!(
        "# Changelog\n\n## [Unreleased]\n\n## [1.1.0] - 2027-02-01\n\nIn short.\n\n### Added\n\n\
         - {long}\n\n## [1.0.0] - 2027-01-01\n\n### Fixed\n\n- A mistake.\n"
    ));

    assert_eq!(
        notes(root.path(), "v1.1.0"),
        format!("\nIn short.\n\n### Added\n\n- {long}\n\n")
    );
    assert_eq!(
        notes(root.path(), "v1.0.0"),
        "\n### Fixed\n\n- A mistake.\n"
    );
}

#[test]
fn relative_links_to_repository_files_are_rewritten_under_the_tag() {
    let changelog = r#"## [1.1.0] - 2027-02-01

See [the guide](docs/guide.md#start), [the readme](README.md), and
[two](docs/a.md) then [three](docs/b.md#part).

A [full address](https://example.com/docs/a.md), [another](<https://example.org/path>),
an [anchor](#here), [padded]( #intro ) and [bracketed](<#here>) and
`[inline](docs/inline.md)` and ``[double `tick`](docs/double.md)`` stay as they are. An
[angle link](<docs/angle.md#part>) is rewritten.

```md
[fenced](docs/fenced.md)
```

~~~md
[tilde](docs/tilde.md)
~~~

    [indented](docs/indented.md)

[last](docs/last.md).
"#;
    let root = repository(changelog);

    assert_eq!(
        notes(root.path(), "v1.1.0"),
        r#"
See [the guide](https://github.com/maybewaityou/herdr-scrum/blob/v1.1.0/docs/guide.md#start), [the readme](https://github.com/maybewaityou/herdr-scrum/blob/v1.1.0/README.md), and
[two](https://github.com/maybewaityou/herdr-scrum/blob/v1.1.0/docs/a.md) then [three](https://github.com/maybewaityou/herdr-scrum/blob/v1.1.0/docs/b.md#part).

A [full address](https://example.com/docs/a.md), [another](<https://example.org/path>),
an [anchor](#here), [padded]( #intro ) and [bracketed](<#here>) and
`[inline](docs/inline.md)` and ``[double `tick`](docs/double.md)`` stay as they are. An
[angle link](<https://github.com/maybewaityou/herdr-scrum/blob/v1.1.0/docs/angle.md#part>) is rewritten.

```md
[fenced](docs/fenced.md)
```

~~~md
[tilde](docs/tilde.md)
~~~

    [indented](docs/indented.md)

[last](https://github.com/maybewaityou/herdr-scrum/blob/v1.1.0/docs/last.md).
"#
    );
    assert_eq!(
        fs::read_to_string(root.path().join("CHANGELOG.md")).expect("changelog"),
        changelog
    );
}

#[test]
fn multiline_inline_code_keeps_its_links_and_rewrites_the_ones_outside() {
    let root = repository(
        r#"## [1.1.0] - 2027-02-01

Run `herdr-scrum hub machine
  NAME`, see [guide](docs/working-with-agents.md), then press `M`.

Inside `code [no](docs/no.md)
still code [also](docs/also.md)`, but [yes](docs/yes.md) is rewritten.

A lone ` backtick does not hide [link](docs/lone.md).
"#,
    );

    assert_eq!(
        notes(root.path(), "v1.1.0"),
        r#"
Run `herdr-scrum hub machine
  NAME`, see [guide](https://github.com/maybewaityou/herdr-scrum/blob/v1.1.0/docs/working-with-agents.md), then press `M`.

Inside `code [no](docs/no.md)
still code [also](docs/also.md)`, but [yes](https://github.com/maybewaityou/herdr-scrum/blob/v1.1.0/docs/yes.md) is rewritten.

A lone ` backtick does not hide [link](https://github.com/maybewaityou/herdr-scrum/blob/v1.1.0/docs/lone.md).
"#
    );
}

/// Whether `path` is in the git tag `tag` of `root`, or `None` when the clone has no such tag.
fn in_tag(root: &Path, tag: &str, path: &str) -> Option<bool> {
    let present = with_git("git")
        .arg("-C")
        .arg(root)
        .args(["rev-parse", "--verify", "--quiet"])
        .arg(format!("refs/tags/{tag}"))
        .output()
        .expect("git rev-parse");
    if !present.status.success() {
        return None;
    }
    let status = with_git("git")
        .arg("-C")
        .arg(root)
        .args(["cat-file", "-e", &format!("{tag}:{path}")])
        .status()
        .expect("git cat-file");
    Some(status.success())
}

#[test]
fn the_notes_of_0_5_0_link_to_files_of_its_tag() {
    let root = Path::new(env!("CARGO_MANIFEST_DIR"));
    let notes = notes(root, "v0.5.0");
    assert!(!notes.contains("](docs/"), "{notes}");

    let prefix = "https://github.com/maybewaityou/herdr-scrum/blob/v0.5.0/";
    let mut urls = Vec::new();
    let mut rest = notes.as_str();
    while let Some(at) = rest.find(prefix) {
        let after = &rest[at..];
        let end = after
            .find(|c: char| c == ')' || c.is_whitespace())
            .unwrap_or(after.len());
        urls.push(after[..end].to_string());
        rest = &after[end..];
    }
    assert_eq!(
        urls,
        [
            "https://github.com/maybewaityou/herdr-scrum/blob/v0.5.0/\
             docs/adr/0007-a-human-confirms-every-push.md",
            "https://github.com/maybewaityou/herdr-scrum/blob/v0.5.0/\
             docs/working-with-agents.md#when-herdr-starts-again",
        ]
    );

    for url in &urls {
        let path = url
            .strip_prefix(prefix)
            .expect("under the tag")
            .split('#')
            .next()
            .expect("a path");
        match in_tag(root, "v0.5.0", path) {
            Some(true) => {}
            Some(false) => panic!("the tag v0.5.0 has no file {path}"),
            // A shallow clone may not have the tag; the file is still checked in this checkout.
            None => assert!(root.join(path).is_file(), "no file {path}"),
        }
    }
}

#[test]
fn a_section_that_is_too_long_gives_its_summary_and_a_link() {
    let root = repository(&format!(
        "## [1.1.0] - 2027-02-01\n\nIn short:\n\n- **New.** A thing.\n\n### Added\n\n- {}\n\n\
         ## [1.0.0] - 2027-01-01\n\n### Fixed\n\n- A mistake.\n",
        "x".repeat(LIMIT)
    ));

    assert_eq!(
        notes(root.path(), "v1.1.0"),
        "\nIn short:\n\n- **New.** A thing.\n\nThese are the main points. The [changelog]\
         (https://github.com/maybewaityou/herdr-scrum/blob/v1.1.0/CHANGELOG.md#110---2027-02-01) \
         has every change of this version.\n"
    );
}

#[test]
fn the_limit_counts_the_rewritten_links() {
    let links = "[a](docs/a.md) ".repeat(8000);
    assert!(links.chars().count() <= LIMIT);
    let root = repository(&format!(
        "## [1.1.0] - 2027-02-01\n\nIn short: [notes](docs/notes.md).\n\n### Added\n\n- {links}\n\n\
         ## [1.0.0] - 2027-01-01\n\n### Fixed\n\n- A mistake.\n"
    ));

    assert_eq!(
        notes(root.path(), "v1.1.0"),
        "\nIn short: [notes](https://github.com/maybewaityou/herdr-scrum/blob/v1.1.0/docs/notes.md).\n\nThese are the main points. The [changelog]\
         (https://github.com/maybewaityou/herdr-scrum/blob/v1.1.0/CHANGELOG.md#110---2027-02-01) \
         has every change of this version.\n"
    );
}

#[test]
fn notes_that_cannot_be_made_are_refused_with_the_reason() {
    let long = "x".repeat(LIMIT);
    let root = repository(&format!(
        "## [Unreleased]\n\n## [1.2.0] - 2027-03-01\n\n{long}\n\n### Added\n\n- {long}\n\n\
         ## [1.1.0] - 2027-02-01\n\n### Added\n\n- {long}\n\n\
         ## [1.0.0] - 2027-01-01\n\n### Fixed\n\n- A mistake.\n"
    ));

    for (tag, reason) in [
        ("v1.0", "has no section \"## [1.0]\""),
        ("Unreleased", "\"## [Unreleased]\" of CHANGELOG.md is empty"),
        ("v1.1.0", "write a summary above its first ### heading"),
        ("v1.2.0", "its summary is too long as well"),
    ] {
        let said = refusal(root.path(), tag);
        assert!(said.contains(reason), "{tag}: {said}");
    }
}
