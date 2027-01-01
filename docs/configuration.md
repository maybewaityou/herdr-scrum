# Configuration

[← README](../README.md) · **English** | [简体中文](configuration.zh-CN.md)

## The file

The settings are in `~/.config/herdr/plugins/config/maybewaityou.scrum/config.toml`, or
in the directory that `HERDR_PLUGIN_CONFIG_DIR` names; `herdr-scrum doctor` prints it.
Whatever it does not set has its default.

On the board, `,` opens the file in [your editor](board.md#your-editor), and what you have
changed counts as soon as you close that. If there is no file yet, you get one in which the
most common settings are commented out. It is only kept if you change something. On [the board
of another machine](machines.md#open-a-board-on-another-machine) as well, `,` opens the file
of the computer that you are looking at.

- An unknown name or another mistake makes the whole file invalid. Commands then print a
  warning and use the built-in defaults for what you run yourself. The steps that run by
  themselves pause what depends on the settings: dispatching from the start queue and choosing a
  machine, starting queued items on this computer, reporting the Base Branch, Automatic Review,
  the Merge Queue, the Definition of Done checks and Prepare Ahead. A tab that was opened just
  before the file became unreadable, or a Rework that was about to begin, does not go on with
  the defaults either: it says why, gives back its place and leaves the step to the next sync.
  The next sync closes that tab. Messages still go out and arrive, Completion Reports that have
  arrived are still taken in, and
  the computer stays online; once the file is corrected, the next sync goes on by itself. A
  board that is open keeps the settings it has and says above the columns in which line the
  mistake is and that dispatch is paused, until you have corrected it. `doctor` says what is
  wrong as well.
- Under `[keys]`, a wrong name or value only means that this one entry has [no effect](#keys).
  The board and `doctor` warn of it, and everything else in the file counts.
- Everything below a `[section]` belongs to it, up to the next one. A setting without a section,
  such as `workspace_mode`, therefore has to be above the first `[...]`. If you insert a section
  at the start of the file, the settings that follow are no longer in the right place, and the
  message says which section one of them is in now and where to move it.
- Commands read the file each time. A board that is open reads `theme`, `locale`, `mouse`,
  `refresh_secs`, `columns` and `details` of `[ui]` only when it opens, and everything else
  again with each refresh. If you change one of these with `,`, the board says that you have to
  reopen it.

## All settings

| Setting | What it is for | More |
|---|---|---|
| `default_board` | the board of commands without `--board` | [Choose a board](commands.md#choose-a-board) |
| `default_sprint_days` | the length of a new sprint, 1 to 31 days (default 14) | |
| `default_agent_kind`, `[agent_args]` | which agent starts, and with which arguments | [Agent kinds and arguments](working-with-agents.md#agent-kinds-and-arguments) |
| `[extra_agent_args.<kind>]` `easy`, `medium`, `hard`, `review`, `finalize` | more arguments by the difficulty of the item, and for Reviewers and Finalizers (default: none) | [Agent kinds and arguments](working-with-agents.md#extra-agent-args) |
| `workspace_mode` | where agents work: `shared`, `per-item` or `worktree` | [Workspace modes](working-with-agents.md#workspace-modes) |
| `agent_language` | the language of briefs and agent replies | [Language](working-with-agents.md#language) |
| `[start]` `prompt_template`, `prompt_template_file` | a task brief of your own | [The task brief](working-with-agents.md#the-task-brief) |
| `[worktree]` `base_branch` | where an item's work starts and is merged back | [Base Branch](working-with-agents.md#base-branch) |
| `[worktree]` `setup`, `setup_timeout_secs` | what prepares a worktree | [Prepare a worktree](working-with-agents.md#prepare-a-worktree) |
| `[review]` `agent` | the default Reviewer | [Agent review](review-and-merge.md#agent-review) |
| `[review]` `fallback_agent` | who reviews while Codex is short of its quota | [When Codex is short of its quota](review-and-merge.md#fallback) |
| `[review]` `auto`, `max_rework` | checks, reviews and Rework without you | [Automatic Review](review-and-merge.md#automatic-review) |
| `[review]` `auto_done` | acceptance without you | [Automatic Acceptance](review-and-merge.md#automatic-acceptance) |
| `[finalize]` `agent`, `merge_args` | tests, merge and cleanup of accepted items | [Accept and merge](review-and-merge.md#accept-and-merge) |
| `[finalize]` `prepare_ahead` | whether the next merge is prepared while one is under way (default: `false`) | [Prepare the next merge ahead](review-and-merge.md#prepare-the-next-merge-ahead) |
| `[agent_tests]` `max_mins` | how long the board waits for a command that an agent runs in the background with `item test`, `item review test` or `item finalize test`, 1 to 1440 minutes (default 60); the setting of the machine that runs it counts | [Commands that an agent waits for](working-with-agents.md#item-test) |
| `[dod]` `items`, `enforce`, `timeout_secs` | what every Done item has to meet | [Definition of Done](review-and-merge.md#definition-of-done) |
| `[dod]` `max_running` | how many items this computer checks at the same time, of all boards together (default: no limit) | [Check Queue](review-and-merge.md#check-queue) |
| `[dor]` `require_acceptance`, `require_points`, `require_description`, `require_dependencies_done`, `max_points`, `enforce` | what every Ready item has to have | [Definition of Ready](sprints.md#definition-of-ready-and-refinement) |
| `[sprint]` `auto_close`, `forecast_sprints` | the end of a sprint, and the forecast | [Timebox, scope and flow](sprints.md#timebox-scope-and-flow) |
| `[sprint_planner]` `skills` | the workflow that the planner follows | [Requirements workflow skills](sprints.md#requirements-workflow-skills) |
| `[sprint_planner]` `backend`, `command`, `args`, `timeout_secs` | what the planner runs | [Planner backend](sprints.md#planner-backend) |
| `[sprint_review]` `tag`, `tag_prefix` | a Git tag for each closed sprint | [Sprint Review](sprints.md#sprint-review) |
| `[wip_limits]` `in_progress`, `review`, `machines` | when a move, start or unblock warns about too much work, and when queued items [start](working-with-agents.md#items-that-start-by-themselves) | [Capacity and WIP limits](sprints.md#capacity-and-wip-limits) |
| `[machines.<name>]` `priority`, `assign`, `max_difficulty` | which machines get new items, which of them first, and how hard their items may be | [Which machines get new items](machines.md#which-machines-get-new-items) |
| `[machines.<name>]` `hand_over_after_mins` | after how many minutes offline other machines go on with the items of one; never without it | [When a machine is offline for too long](machines.md#when-a-machine-is-offline-for-too-long) |
| `[machines.<name>]` `alias` | a name to show a machine by on the board, 1 to 20 display columns; only for display, and set on the main machine for all computers | [Machine aliases](machines.md#machine-aliases); the board and `hub machine` can [set it for you](machines.md#set-an-alias-or-a-colour) |
| `[machines.<name>]` `color` | the colour of a machine on the board: one of 16 names, such as `violet` or `orange`, or `#rrggbb` (default: one that the board gives it); set on the main machine for all computers | [Machine colours](machines.md#machine-colours); the board and `hub machine` can [set it for you](machines.md#set-an-alias-or-a-colour) |
| `[facilitator]` `enabled`, `standup_at`, `approval_after_mins`, `impediment_after_hours`, `aging_after_hours`, `refine_below` | reminders and Escalations | [Facilitator](facilitator-and-notifications.md#facilitator) |
| `[notifications]` `enabled`, `command` | desktop notifications | [Notifications](facilitator-and-notifications.md#notifications) |
| `[backup]` `dir`, `interval_hours`, `keep` | automatic backups | [Backup and restore](commands.md#backup-and-restore) |
| `[ui]` `diff_command` | what `D` runs | [Looking at the changes](review-and-merge.md#looking-at-the-changes) |
| `[ui]` `theme`, `locale`, `columns`, `details`, `animations`, `mouse`, `refresh_secs` | the board on the screen | [The look of the board](#the-look-of-the-board) |
| `[keys]` | the keys of the board | [Keys](#keys) |
| `[boards.<slug>]` | other settings for a single board | [Settings for one board](#settings-for-one-board) |

## Settings for one board

One config file serves every board, but repositories differ in their branches
and habits. `[boards.<slug>]` changes settings for a single board
(`herdr-scrum boards` lists the slugs):

```toml
[boards.my-repo]
workspace_mode = "worktree"

[boards.my-repo.worktree]
base_branch = "develop"
setup = "pnpm install"

[boards.my-repo.review]
agent = "codex"

[boards.my-repo.finalize]
agent = ""           # this board accepts into Done without a finalizer
```

- `worktree`, `review`, `finalize` and `facilitator` are merged field by field:
  whatever the board does not set comes from the global section. `dod` and `dor`
  replace the global section as a whole. Only `[dod] max_running` stays as it is, because it is
  about the computer: a board cannot have its own.
- An empty string goes back to the default instead of the global value:
  `agent = ""` under `finalize` turns the gate off, `setup = ""` under `worktree`
  turns the setup off, and `base_branch = ""` means the main checkout's current
  branch when an item starts.
- `base_branch` used to be in `[finalize]` and still works there, globally and
  per board. If both sections set it, `[worktree]` wins; a board's setting always
  wins over a global one.
- `doctor` warns about an override whose slug matches no board.

## The look of the board

```toml
[ui]
refresh_secs = 10   # 1..=300
mouse = true
theme = "default"   # follows the terminal; or "dark", "light", "mono"
locale = "en"       # or "zh"
columns = ["backlog", "ready", "in-progress", "blocked", "review", "done"]
details = false     # true: the board opens with the Details panel
animations = true   # false: cards jump to another column, and progress bars stay still
diff_command = "git diff {base}...{branch}"   # what `D` runs
```

`[ui] columns` sets the column subset and order; unknown or duplicate names are ignored
and an empty list restores the standard six. The board page explains
[`details`](board.md#details), `animations` for [cards that change
columns](board.md#cards-that-change-columns) and [the light on a progress
bar](board.md#the-light-on-a-progress-bar), and [`mouse` and
`refresh_secs`](board.md#mouse-undo-and-refresh).

### Theme

`[ui] theme` sets the colours of the TUI:

| Value | Colours |
|---|---|
| `"default"` | Tokyo Night, in a dark or a light variant to suit the background of your terminal |
| `"dark"` | always the dark variant |
| `"light"` | always the light variant |
| `"mono"` | only the colours that your terminal itself defines |

For `default`, the board asks the terminal for its background once, when it opens; in a
Herdr pane, Herdr passes on what your terminal said. If there is no answer within about a
tenth of a second, the board is dark. Set `"light"` if that happens in a light terminal,
for example over a slow connection. Reopen the board after you change the background.
Unknown names mean `default`.

### Language

`[ui] locale = "zh"` localizes the TUI: the header, the cards, the details with the
notes that the board itself writes into the history, the footer, the help, the forms,
every overlay (the standup, Sprint Review and Retrospective as well), the hints of the
planner, and all status messages of the board, also why it does not start, review, return
or accept an item. What you and the agents write stays as it is. The warnings that the
board itself gives after a move, a Rework, an acceptance, unblocking, starting an agent,
dispatching an item to another machine or taking in work from one are in Chinese too,
with paths, commands and errors from elsewhere left as they are. Other detailed errors
that messages quote from the store, the services, Git and Herdr remain English, as in
the CLI, whose output stays English so agents can parse it, like the documents that are
written to `docs/`. Unknown locales fall back to English.

## Keys

`[keys]` overrides single-character actions. Action names: `new_item`, `edit`, `move`,
`start`, `review`, `rework`, `diff`, `prompt`, `done`, `block`, `unblock`, `rename`,
`link`, `unlink`, `focus`, `plan`, `archive`, `rank_up`, `rank_down`, `mark`, `filter`,
`clear_filter`, `reload`, `help`, `quit`, `sprint_start`, `sprint_edit`, `sprint_close`,
`sprint_history`, `sprint_review`, `retro`, `standup`, `planner`, `toggle_cancelled`,
`toggle_archived`, `toggle_details`, `toggle_expand`, `burndown`, `cfd`, `flow`, `swimlane`,
`your_turn`, `depend`, `assign`, `follow_ups`, `boards`, `edit_config`, `push`. Arrows, Enter, Esc,
Ctrl-* and the detail scroll keys stay fixed.

`quit` (`q`) steps back wherever you are not typing: on the board it clears the marks, the
filter, an expanded column or a closed sprint view before it quits, in an overlay without a
text input it closes, in a selector it cancels and in a confirmation it answers no. Where you
type, it is a letter. See [Keys](board.md#keys).

`toggle_expand` (`z`) expands the current column, or restores all columns; while one is
expanded its neighbours keep their width, the other columns are hidden, and its cards show
more content. See [Columns](board.md#columns) and [Cards in an expanded
column](board.md#cards-in-an-expanded-column).

An entry has no effect if its name is no action, if its value is not a string of one character, or
if another action has that key. The line above the columns names each of these entries with the
reason until you have corrected it, and so does `doctor`. A setting that belongs above the first
`[...]`, such as `workspace_mode`, is to be moved there. If two entries want the same key, only
one of them gets it, and the other action keeps the key it had.

The key of an action that you move to another one is free: with `edit = "x"`, `new_item` can have
`e`. Two actions can also change places, as with `start = "e"` and `edit = "s"`. The order of the
entries does not matter.

Some actions came with version 0.4.0: `diff` (`D`), `rework` (`w`), `retro` (`T`),
`toggle_details` (`i`), `toggle_expand` (`z`), `your_turn` (`y`), `boards` (`o`), `depend` (`a`),
`follow_ups` (`O`), `assign` (`M`) and `edit_config` (`,`). `flow` (`Q`) and `push` (`>`) came
with 0.5.0. If you bind another action to one of these keys, it is yours, also after an update that
brings such an action. The later action then has no key until you give it one; the help (`?`)
shows it with `no key` and the name to set.

```toml
[keys]
your_turn = "y"
boards = "o"
follow_ups = "O"
new_item = "n"
move = "m"
assign = "M"
start = "s"
review = "v"
done = "d"
push = ">"
filter = "/"
reload = "r"
edit_config = ","
help = "?"
quit = "q"
```
