# Development

[← README](../README.md) · **English** | [简体中文](development.zh-CN.md)

## Build and run

```bash
cargo build --release
./target/release/herdr-scrum doctor
herdr plugin link ~/Projects/herdr-scrum
herdr plugin action list --plugin maybewaityou.scrum
```

`herdr plugin link` does not run build commands; build the binary yourself first.

Open the board from Herdr, or run:

```bash
./target/release/herdr-scrum board
```

A debug build (`cargo run`) refuses to open your real board, because opening it
migrates the database schema. Give it a temporary one:

```bash
T=$(mktemp -d) && mkdir "$T/state" "$T/config"
HERDR_PLUGIN_STATE_DIR="$T/state" HERDR_PLUGIN_CONFIG_DIR="$T/config" cargo run -- board
```

## Layout

- `herdr-plugin.toml` — Herdr plugin manifest
- `scripts/` — plugin pane entrypoints (`open-standup.sh`, `show-standup.sh`,
  `show-diff.sh`), `modules.sh`, which lists the modules of `src/`, and
  `release-notes.sh`, which prints the notes of a release
- `skills/herdr-scrum/` — portable Agent Skill for driving the board from an agent
- `src/domain/` — board/item/sprint types and the state machine
- `src/store/` — SQLite schema, migrations and repository
- `src/service/` — start, edit and metadata-badge workflows
- `src/herdr/` — typed client for the Herdr CLI
- `src/hub/` — HTTP client for the hub and its event stream, connection codes, the file with
  the token, signatures, messages and files
- `src/tui/` — ratatui board
- `src/commands/` — CLI subcommands
- `docs/` — these pages, each in English and Chinese, and what is behind the design: the
  [decisions](adr), the [roadmap](roadmap.md) and the
  [Scrum Guide 2020](scrum-guide-2020.zh-CN.md), both in Chinese. The terms are in
  [`GLOSSARY.md`](../GLOSSARY.md)

To find the file to change, list what each module of `src/` is for, in all of it or in one
of its directories:

```bash
scripts/modules.sh
scripts/modules.sh service
```

Each line is the path of a module and the first sentence of the `//!` comment at its
beginning. A test fails if a module has none. Test modules are not listed.

A form on the board uses a ratatui `Table` for field alignment, a `List` for each
dropdown, rounded `Block` borders and a centered `Create` button.

## Checks

[`AGENTS.md`](../AGENTS.md) lists the checks that every change has to pass, the design
rules, and which page to update for which change.

`cargo test --test integration docs` checks the documentation alone: that each link leads
to a file and a heading that exist, that a page has the same structure in both languages,
and that the README links to every page.

`scripts/slow-tests.sh` runs the tests and lists the slowest ones, the time of each module
and the total; `scripts/slow-tests.sh unit` or `scripts/slow-tests.sh integration` runs only
the unit tests or only the integration tests.

## Publishing

This repository is a normal GitHub repo. Add the `herdr-plugin` topic so the
Herdr marketplace index picks it up, then users can install it with:

```bash
herdr plugin install maybewaityou/herdr-scrum --yes
```

Tagging `vX.Y.Z` runs `.github/workflows/release.yml`, which audits
dependencies and publishes a GitHub release with that version's changelog
section as its notes. A release has no prebuilt packages, because Herdr builds
the plugin from source.

GitHub takes no more than 125,000 characters for the notes. Of a longer section, they
only have the summary, which is what comes before its first `###` heading, and a link to
the whole section. To see the notes before you tag, run:

```bash
scripts/release-notes.sh v0.4.0
```

It fails if the version has no section, or if a section that is too long has no summary.

## Dependencies

`cargo audit` reports no vulnerabilities or warnings. Date and time handling
uses [`jiff`](https://github.com/BurntSushi/jiff) 1.1, which is actively
maintained; the previous `chrono` dependency (flagged by `RUSTSEC-2026-0543`
as unmaintained) has been removed.
