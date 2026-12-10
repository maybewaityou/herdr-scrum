# herdr-scrum

A lightweight personal Scrum board for agent work, built as a [Herdr](https://herdr.dev) plugin.

> Status: **M0 skeleton**. The board UI and Herdr client are in place; the SQLite
> store and Scrum workflow land in M1/M2. See [PLAN.md](PLAN.md).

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

## Commands (M0)

```bash
herdr-scrum doctor     # print Herdr/plugin/env diagnostics
herdr-scrum board      # open the TUI board
herdr-scrum startup    # startup hook (currently a no-op)
```

More commands are listed in [PLAN.md](PLAN.md).

## Security

A Herdr plugin is ordinary code that runs as your user and can call the full
Herdr CLI. Review the manifest and source before installing third-party plugins.

## Layout

- `herdr-plugin.toml` — Herdr plugin manifest
- `src/herdr/` — typed client for the Herdr CLI
- `src/tui/` — ratatui board
- `src/commands/` — CLI subcommands
- `PLAN.md` — product and implementation plan
