# herdr-scrum

**English** | [简体中文](README.zh-CN.md)

A lightweight personal Scrum board for agent work, built as a [Herdr](https://herdr.dev)
plugin: you plan and decide, coding agents do the work.

- A board with six columns, Backlog / Ready / In Progress / Blocked / Review / Done, in the
  terminal, and a CLI with `--json` for agents.
- Starts a coding agent for an item, in a shared workspace or in a Git worktree of its own,
  and follows its status, even while the board is closed.
- Agents report finished work. **Done is up to you** by default; a second agent can review
  the work first, or take the whole way to the merge without you.
- Sprints with a goal, a planner, a Definition of Done, burndown, velocity and standup.
- Tells you when an item needs you, and only then.

## Install

You need Herdr `>= 0.9.5`, Rust `1.89+` and macOS or Linux. The plugin is in the Herdr
marketplace:

```bash
herdr plugin install maybewaityou/herdr-scrum --yes
```

`--yes` (short `-y`) skips the confirmation, and `--ref vX.Y.Z` pins a release. Herdr builds
the plugin from source and does not put it on `PATH`. To call the CLI as `herdr-scrum`, link
it once (`~/.local/bin` has to be on your `PATH`):

```bash
ln -s "$(herdr plugin list --plugin maybewaityou.scrum --json |
  jq -r '.result.plugins[0].plugin_root')/target/release/herdr-scrum" ~/.local/bin/
```

## Quick start

1. In a Git repository in Herdr, open its board, best with
   [a shortcut](docs/board.md#open-the-board):

   ```bash
   herdr plugin action invoke maybewaityou.scrum.board
   ```

2. `n` creates an item. Move it to Ready with `m`, and press `s` to start an agent on it.
3. When the agent reports, the item is in Review. `D` shows the changes; `d` accepts the
   item, and `w` returns it with your reason.
4. `S` starts a sprint, and `G` plans one with you in a chat.

| Key | |
|---|---|
| `h` `j` `k` `l`, Enter | move around, show an item in full |
| `n` `e` `m` | new item, edit, move |
| `s` `f` `p` | start an agent, go to it, send it a message |
| `D` `v` `w` `d` | see the changes, have them reviewed, return the item, accept it |
| `y` `o` | next item that waits for you, all your boards |
| `/` `?` `q` | filter, all keys, step back or quit |

```bash
herdr-scrum item new "Fix login timeout" --points 3
herdr-scrum item list
herdr-scrum item move S-1 ready
herdr-scrum item start S-1 --agent claude
herdr-scrum item show S-1
herdr-scrum item move S-1 done
herdr-scrum push                    # what is merged, after one confirmation
herdr-scrum sprint start --name sprint-1 --days 14 --goal "ship M1"
herdr-scrum standup
herdr-scrum doctor                  # is everything set up?
```

## Documentation

| Page | What is in it |
|---|---|
| [The board](docs/board.md) | shortcut, header and cards, [your turn](docs/board.md#your-turn), [all boards](docs/board.md#all-boards), [all keys](docs/board.md#keys), forms |
| [Commands](docs/commands.md) | [examples of the commands](docs/commands.md#commands-by-example), choosing a board, [dependencies](docs/commands.md#dependencies), import and export, [backup](docs/commands.md#backup-and-restore) |
| [Sprints](docs/sprints.md) | [planner](docs/sprints.md#sprint-planner), goals, Definition of Ready, Sprint Review and Retrospective |
| [Reports](docs/reports.md) | standup, burndown, cumulative flow, velocity, Impediments |
| [Working with agents](docs/working-with-agents.md) | starting them, [workspace modes](docs/working-with-agents.md#workspace-modes), worktree setup, task brief, messages, [Agent Skill](docs/working-with-agents.md#agent-skill) |
| [Review and merge](docs/review-and-merge.md) | seeing the changes, [Definition of Done](docs/review-and-merge.md#definition-of-done), review, Rework, merge, [doing it without you](docs/review-and-merge.md#automatic-review), [pushing](docs/review-and-merge.md#push-what-is-merged) |
| [Several machines](docs/machines.md) | [supported systems](docs/machines.md#supported-systems), connecting your computers, which are online, [sharing a board](docs/machines.md#share-a-board), [opening it on another machine](docs/machines.md#open-a-board-on-another-machine), [the latest commits on each](docs/machines.md#the-base-branch-on-every-machine), [what to do when it fails](docs/machines.md#when-something-is-wrong) |
| [Facilitator and notifications](docs/facilitator-and-notifications.md) | reminders, [what you are told](docs/facilitator-and-notifications.md#notifications), [background timer](docs/facilitator-and-notifications.md#background-timer) |
| [Configuration](docs/configuration.md) | [every setting](docs/configuration.md#all-settings), [what is set](docs/configuration.md#see-what-is-set), settings for one board, theme, language, keys |
| [Updating and going back](docs/updating.md) | update, version, [an older version](docs/updating.md#go-back-to-an-older-version), uninstall |
| [Development](docs/development.md) | building, layout, checks, publishing |

The [changelog](CHANGELOG.md) says what is new, and the [glossary](GLOSSARY.md) what the
terms mean.

## Security

A Herdr plugin is ordinary code that runs as your user and can call the full Herdr CLI.
Review the manifest and source before installing third-party plugins.

## License

MIT. See [LICENSE](LICENSE).
