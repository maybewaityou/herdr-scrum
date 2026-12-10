# herdr-scrum

A lightweight personal Scrum board for agent work, built as a [Herdr](https://herdr.dev) plugin.

> Status: **M1**. SQLite store, item/sprint CLI and a read-only TUI are working.
> Herdr workspace/agent automation lands in M2. See [PLAN.md](PLAN.md).

## What it will do

- Six-column board: Backlog / Ready / In Progress / Blocked / Review / Done
- Sprint timebox, velocity, daily standup, sprint close (unfinished items return to Backlog)
- Link a work item to a Herdr workspace / pane / agent
- Start an item as a new Herdr workspace + coding agent in one action
- Agent status flows back to the board, but **Done requires human confirmation**
- Workspace/pane metadata badges so task state is visible in the Herdr sidebar
- CLI with `--json`, so agents can create and move work items too

## Requirements

- Herdr `>= 0.9.5`
- Rust toolchain (for a local build)
- macOS or Linux

## Local development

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

## Key binding

Herdr 0.9.5 keeps keybindings in the user config, not in the plugin manifest.
Add this to `~/.config/herdr/config.toml`:

```toml
[[keys.command]]
key = "prefix+alt+s"
type = "plugin_action"
command = "maybewaityou.scrum.board"
description = "Scrum board"
```

`prefix+s` is intentionally avoided because the author's Herdr config uses it
for `settings`. You can always open the board with:

```bash
herdr plugin action invoke maybewaityou.scrum.board
```

## Commands (M1)

The global `--board <slug|id>` selects a board; without it the board is
resolved from the current workspace's repo, then created on first use.

```bash
# Board (read-only in M1: h/l columns, j/k items, r reload, q quit)
herdr-scrum board
herdr-scrum --board demo board

# Items
herdr-scrum item new "Fix login timeout" --points 3
herdr-scrum item new "Write spike notes" --kind spike --sprint backlog
herdr-scrum item list
herdr-scrum item list --status review --json
herdr-scrum item show S-1
herdr-scrum item move S-1 ready
herdr-scrum item move S-1 in-progress
herdr-scrum item move S-1 review
herdr-scrum item move S-1 done

# Sprints
herdr-scrum sprint start --name sprint-1 --days 14 --goal "ship M1"
herdr-scrum sprint current
herdr-scrum sprint close

# Diagnostics
herdr-scrum boards
herdr-scrum doctor
```

`item new` joins the active sprint by default (`--sprint auto`); use
`--sprint backlog` to keep an item in the product backlog. `sprint close`
returns unfinished sprint items to the backlog and records velocity.

The state machine is strict: `Ready → In Progress → Review → Done`. Done can
only be reached through Review.

More commands are listed in [PLAN.md](PLAN.md).

## Security

A Herdr plugin is ordinary code that runs as your user and can call the full
Herdr CLI. Review the manifest and source before installing third-party plugins.

## Layout

- `herdr-plugin.toml` — Herdr plugin manifest
- `open-board.sh` — opens the board through `herdr plugin pane open`
- `src/domain/` — board/item/sprint types and the state machine
- `src/store/` — SQLite schema, migrations and repository
- `src/herdr/` — typed client for the Herdr CLI
- `src/tui/` — ratatui board
- `src/commands/` — CLI subcommands
- `PLAN.md` — product and implementation plan
