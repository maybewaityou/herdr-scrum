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
  `show-diff.sh`), `modules.sh`, which lists the modules of `src/`,
  `release-notes.sh`, which prints the notes of a release, and
  `integration-shard.sh`, which runs one shard of the integration tests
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

## A new version of the database

The steps up to schema v71 are in `src/store/migrations.rs` and stay as they are. Each
later version takes one new file and one new line:

1. Create `src/store/migrations/v72.rs`, with the number after the last one. Its comment
   says what the version adds, and whether a backup, a restore and a copy for other
   machines have it.

   ```rust
   //! v72 records the colour of an item. A backup, a restore and a copy have it.

   use rusqlite::Connection;

   use super::add_columns;

   pub(super) fn upgrade(conn: &Connection) -> Result<(), rusqlite::Error> {
       add_columns(conn, &[("item", "colour", "TEXT")])
   }
   ```

2. Add the line `v72,` at the end of `versions!` in `src/store/migrations.rs`. The schema
   version of the program is the number of the last line.

If an upgrade is interrupted, its last step runs again the next time. So a step has to
work on a database that already has some of its changes: use `add_columns`, `widen_check`
and `IF NOT EXISTS`.

A step must not add entries to the history of items (`item_event`), as the one to v15 did. A
computer upgrades the copies that it gets from a main machine with an older version, and the
numbers of these entries have to stay the same as there: an answer of the main machine names
the last entry of the item, and the other computer compares that with its copy. With an entry
of its own, an old copy would seem to have a change that is not in it, and the next edit would
begin with the old text.

If `main` has a version with the same number when you merge it, keep that one, and give
yours the next number: in the name of its file, its line and its tests.

`cargo test store::migrations` fails if a number is missing or there twice, and if a file
is not in the list or not formatted. `cargo fmt` does not find these files; format them
with `rustfmt --edition 2024 src/store/migrations/*.rs`.

## Checks

[`AGENTS.md`](../AGENTS.md) lists the checks that every change has to pass, the design
rules, and which page to update for which change.

`cargo test --test integration docs` checks the documentation alone: that each link leads
to a file and a heading that exist, that a page has the same structure in both languages,
and that the README links to every page.

`scripts/slow-tests.sh` runs the tests and lists the slowest ones, the time of each module
and the total; `scripts/slow-tests.sh unit` or `scripts/slow-tests.sh integration` runs only
the unit tests or only the integration tests.

Tests tell the programs and stand-ins that they start which process of the tests has started
them, in `HERDR_SCRUM_TEST_PID`. A debug build of `herdr-scrum` that finds it ends when that
process is gone, however the test ended, so that no `hub run`, `watch run` or board stays
behind. A release build does not read the variable. Stand-ins end on the same process, or
when the test removes the directory that it gave them.

## Continuous integration

`.github/workflows/ci.yml` runs on every push to `main` and every pull request. Its jobs run at
the same time:

- **Format and Clippy** — `cargo fmt --all -- --check` and
  `cargo clippy --all-targets --locked -- -D warnings`.
- **Unit tests** — `cargo test --bins --locked`.
- **Integration tests** — `integration` in three shards, as a matrix with `fail-fast: false`, so
  that one failing shard still lets the other two finish.
- **Release build** — `cargo build --release --locked`.
- **MSRV 1.89** — `cargo +1.89 check --all-targets --locked`.

Each job that compiles caches the compiled dependencies in `target` with `actions/cache`. The key
holds the Rust version, the hash of `Cargo.lock` and the job name (`github.job`). Before the cache
is saved, `scripts/ci-drop-own-output.sh` removes what this repository built itself, in both the
current Cargo layout and the older one that Rust 1.89 uses, so only dependencies are cached. A
cache that is missing or cannot be restored leaves the job to compile as usual.

The integration job runs shard `N` of `COUNT` with `scripts/integration-shard.sh N COUNT`. The
script takes the test names from `cargo test --test integration --locked -- --list`, sorts them
and deals them round-robin to the shards, so a new test lands in a shard without a list here. It
fails when it cannot take the list, when the list is empty, or when any shard would be empty. To
run one shard on your own machine:

```bash
scripts/integration-shard.sh 1 3
scripts/integration-shard.sh 1 3 --print   # only list its tests
```

Arguments after the count go to the test binary, such as `--test-threads=8`.

### Skipping CI

Set the repository variable `SKIP_CI` to `true` to skip every job:

```bash
gh variable set SKIP_CI --body true
```

When it is not set or has any other value, the jobs run as usual. A manual run through
`workflow_dispatch` (Actions → CI → Run workflow) ignores the variable for that run. Turn the jobs
back on with:

```bash
gh variable set SKIP_CI --body false
```

Putting `[skip ci]` in a commit message skips only the runs of that commit.

Skipping has a risk: some problems show up only in the environment of CI. On 2027-01-01 two of
them reached `main`: code that Rust 1.89 refuses to compile, and test code that failed because
`/bin/sh` on the runner is dash rather than bash. Run the checks locally before you skip, or run
the workflow once by hand after.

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

GitHub takes no more than 125,000 characters for the notes, counted after the links are
rewritten. Relative links to files of the repository become full addresses under the
tag of the version, with their anchor, so that they open on the release page. Full
addresses, anchor-only links, and text in code blocks and inline code stay as they are.
Of a longer section, the notes only have the summary, which is what comes before its
first `###` heading, and a link to the whole section. To see the notes before you tag,
run:

```bash
scripts/release-notes.sh v0.6.0
```

It fails if the version has no section, or if a section that is too long has no summary.

## Dependencies

`cargo audit` reports no vulnerabilities or warnings. Date and time handling
uses [`jiff`](https://github.com/BurntSushi/jiff) 1.1, which is actively
maintained; the previous `chrono` dependency (flagged by `RUSTSEC-2026-0543`
as unmaintained) has been removed.
