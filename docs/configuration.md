# Configuration

[← README](../README.md) · **English** | [简体中文](configuration.zh-CN.md)

## The file

The settings are in `~/.config/herdr/plugins/config/maybewaityou.scrum/config.toml`, or
in the directory that `HERDR_PLUGIN_CONFIG_DIR` names; `herdr-scrum doctor` prints it.
Whatever it does not set has its default.

On the board, `,` opens the file in [your editor](board.md#your-editor), and what you have
changed counts as soon as you close that. If there is no file yet, you get one in which the
most common settings are commented out. It is only kept if you change something. If you have a
file already, [`config template`](#see-what-is-set) prints the same text. On [the board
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

## See what is set

```bash
herdr-scrum config list                      # every setting
herdr-scrum config list machines             # one section
herdr-scrum config list review.auto_done     # one setting
herdr-scrum --board my-repo config list      # as they are for one board
herdr-scrum config template                  # what a new file starts with, to copy from it
```

Neither command changes anything. `config list` says for each setting what it can be, its default,
and what it is now:

```text
[review] max_rework
  How often in a row Automatic Review may return an item
  Values: 0 or more · Default: 2
  Now: 1 ([boards.my-repo])
```

- In parentheses is where the value is from: the default, `config.toml`, or the section for the
  board that you have named with `--board`, under its slug here or on its main machine if it is
  joined (see [Settings for one board](#settings-for-one-board)). Without `--board`, these are the
  values for all boards, and `[boards.<slug>]` lists what single boards have instead.
- It knows the settings of this computer only, also for the board of another machine. An item that
  comes from there [brings some of its settings
  along](machines.md#how-an-item-starts-there).
- If something else counts than what is written, both are there:
  `Now: 300 (config.toml; written there: 1000)`.
- Where you choose the name, as in `[machines.<name>]`, it lists what can be set, and below that
  what you have set for each. `config list machines.mini` shows everything for one of them.
- If the file cannot be read, it says why and in which line, lists the settings with their defaults,
  and ends with an error.
- The descriptions are those of the table below, in the [language](#language) of the board. With
  `--json`, the names of the fields are the same in every language.
- It shows commands and arguments as they are in the file. None of the settings is a secret: the
  token and the key for the [hub](machines.md) are not in this file.

## All settings

| Setting | Values | Default | What it is for | More |
|---|---|---|---|---|
| `default_board` | a slug or number that `herdr-scrum boards` lists | none | The board of commands without `--board`; without it, that of the repository you are in | [Choose a board](commands.md#choose-a-board) |
| `default_sprint_days` | 1 to 31 | `14` | How many days a new sprint takes | [Sprint](sprints.md#timebox-scope-and-flow) |
| `default_agent_kind` | a kind of agent, such as `"claude"`, `"codex"` or `"pi"` | `"claude"` | Which agent starts | [Agent kinds and arguments](working-with-agents.md#agent-kinds-and-arguments) |
| `[agent_args]` `<kind>` | a list of strings, such as `["--dangerously-skip-permissions"]` | `[]` | The arguments that agents of this kind start with | [Agent kinds and arguments](working-with-agents.md#agent-kinds-and-arguments) |
| `[extra_agent_args.<kind>]` `easy` | a list of strings, such as `["--effort", "medium"]` | `[]` | More arguments for an agent of this kind that works on an easy item | [Extra arguments](working-with-agents.md#extra-agent-args) |
| `[extra_agent_args.<kind>]` `medium` | a list of strings | `[]` | The same for a medium item, or one without a difficulty | [Extra arguments](working-with-agents.md#extra-agent-args) |
| `[extra_agent_args.<kind>]` `hard` | a list of strings | `[]` | The same for a hard item | [Extra arguments](working-with-agents.md#extra-agent-args) |
| `[extra_agent_args.<kind>]` `review` | a list of strings | `[]` | The same for a Reviewer, whatever the difficulty | [Extra arguments](working-with-agents.md#extra-agent-args) |
| `[extra_agent_args.<kind>]` `finalize` | a list of strings | `[]` | The same for a Finalizer, whatever the difficulty | [Extra arguments](working-with-agents.md#extra-agent-args) |
| `workspace_mode` | `"shared"`, `"per-item"` or `"worktree"` | `"shared"` | Where agents work: in a tab for each item, a workspace for each, or a Git worktree for each | [Workspace modes](working-with-agents.md#workspace-modes) |
| `agent_language` | `"en"`, `"zh"` or the name of another language | `"en"` | The language of briefs and agent replies | [Language](working-with-agents.md#language) |
| `[start]` `prompt_template` | a text with placeholders, such as `"{key}: {title}"` | none | A task brief of your own instead of the built-in one | [The task brief](working-with-agents.md#the-task-brief) |
| `[start]` `prompt_template_file` | the path of a file | none | The same from a file; set only one of the two | [The task brief](working-with-agents.md#the-task-brief) |
| `[worktree]` `base_branch` | a branch, such as `"main"` or `"origin/main"` | none | Where an item's work starts and is merged back; without it, the branch of the main checkout | [Base Branch](working-with-agents.md#base-branch) |
| `[worktree]` `setup` | a shell command, such as `"pnpm install"` | none | What prepares a worktree before its agent starts | [Prepare a worktree](working-with-agents.md#prepare-a-worktree) |
| `[worktree]` `setup_timeout_secs` | 1 to 7200 | `600` | How many seconds `setup` may take, and copying the files of `.worktreeinclude` | [Prepare a worktree](working-with-agents.md#prepare-a-worktree) |
| `[review]` `agent` | a kind of agent, such as `"codex"` | that of `default_agent_kind` | The default Reviewer | [Agent review](review-and-merge.md#agent-review) |
| `[review]` `fallback_agent` | a kind of agent, such as `"pi"` | none | Who reviews while Codex is short of its quota | [When Codex is short of its quota](review-and-merge.md#fallback) |
| `[review]` `auto` | `true` or `false` | `false` | Whether what is reported is checked, reviewed and returned for Rework without you | [Automatic Review](review-and-merge.md#automatic-review) |
| `[review]` `max_rework` | 0 or more | `2` | How often in a row Automatic Review may return an item | [Automatic Review](review-and-merge.md#automatic-review) |
| `[review]` `auto_done` | `true` or `false` | `false` | Whether what a Reviewer approves is accepted without you | [Automatic Acceptance](review-and-merge.md#automatic-acceptance) |
| `[finalize]` `agent` | a kind of agent, such as `"claude"` | none | Who tests and merges what you accept; without it, an accepted item is Done at once | [Accept and merge](review-and-merge.md#accept-and-merge) |
| `[finalize]` `merge_args` | a list of strings, such as `["--ff-only"]` | `["--no-ff"]` | The arguments of the `git merge` into the Base Branch | [Accept and merge](review-and-merge.md#accept-and-merge) |
| `[finalize]` `prepare_ahead` | `true` or `false` | `false` | Whether the next merge is prepared while one is under way | [Prepare the next merge ahead](review-and-merge.md#prepare-the-next-merge-ahead) |
| `[finalize]` `base_branch` | a branch, such as `"main"` | none | The former place of `[worktree] base_branch`, which counts if both are set | [Settings for one board](#settings-for-one-board) |
| `[agent_tests]` `max_mins` | 1 to 1440 | `60` | How many minutes the board waits for a command that an agent runs in the background with `item test`, `item review test` or `item finalize test`; the setting of the machine that runs it counts | [Commands that an agent waits for](working-with-agents.md#item-test) |
| `[dod]` `items` | a list, such as `[{ text = "Tests pass", check = "cargo test" }]` | `[]` | What every Done item has to meet, and the shell command that checks it if there is one | [Definition of Done](review-and-merge.md#definition-of-done) |
| `[dod]` `enforce` | `"off"`, `"warn"` or `"block"` | `"warn"` | Whether these checks run, and whether one that fails only warns or keeps the item from being Done | [Definition of Done](review-and-merge.md#definition-of-done) |
| `[dod]` `timeout_secs` | 1 to 7200 | `600` | How many seconds each check may take | [Definition of Done](review-and-merge.md#definition-of-done) |
| `[dod]` `max_running` | 1 or more | none | How many items this computer checks at the same time, of all boards together; without it, there is no limit | [Check Queue](review-and-merge.md#check-queue) |
| `[dor]` `require_acceptance` | `true` or `false` | `false` | Whether a Ready item needs acceptance criteria | [Definition of Ready](sprints.md#definition-of-ready-and-refinement) |
| `[dor]` `require_points` | `true` or `false` | `false` | Whether a Ready item needs an estimate | [Definition of Ready](sprints.md#definition-of-ready-and-refinement) |
| `[dor]` `require_description` | `true` or `false` | `false` | Whether a Ready item needs a description | [Definition of Ready](sprints.md#definition-of-ready-and-refinement) |
| `[dor]` `require_dependencies_done` | `true` or `false` | `false` | Whether a Ready item may not wait for another one that is unfinished | [Definition of Ready](sprints.md#definition-of-ready-and-refinement) |
| `[dor]` `max_points` | 0 or more | none | How many points a Ready item may have; a larger one has to be split | [Definition of Ready](sprints.md#definition-of-ready-and-refinement) |
| `[dor]` `enforce` | `"off"`, `"warn"` or `"block"` | `"warn"` | Whether these rules count, and whether they only warn or keep an item from being Ready | [Definition of Ready](sprints.md#definition-of-ready-and-refinement) |
| `[sprint]` `auto_close` | `true` or `false` | `false` | Whether a sprint is closed by itself after its last day | [Timebox, scope and flow](sprints.md#timebox-scope-and-flow) |
| `[sprint]` `forecast_sprints` | 1 to 20 | `3` | How many closed sprints the forecast is the average of | [Timebox, scope and flow](sprints.md#timebox-scope-and-flow) |
| `[sprint_planner]` `skills` | `"auto"`, `"off"`, `"mattpocock"` or `"superpowers"` | `"auto"` | The installed workflow that the planner follows | [Requirements workflow skills](sprints.md#requirements-workflow-skills) |
| `[sprint_planner]` `backend` | `"pi"`, `"claude"`, `"codex"` or `"omp"` | `"pi"` | What the planner runs | [Planner backend](sprints.md#planner-backend) |
| `[sprint_planner]` `command` | a program, such as `"my-agent"` | none | What the planner runs if `backend` is not set | [Planner backend](sprints.md#planner-backend) |
| `[sprint_planner]` `args` | a list of strings, such as `["--print", "--session", "{session}"]` | those for `pi` | The arguments of `command`, if `backend` is not set | [Planner backend](sprints.md#planner-backend) |
| `[sprint_planner]` `timeout_secs` | 1 to 3600 | `180` | How many seconds the planner may take for an answer | [Planner backend](sprints.md#planner-backend) |
| `[sprint_review]` `tag` | `true` or `false` | `false` | Whether each closed sprint gets a Git tag | [Sprint Review](sprints.md#sprint-review) |
| `[sprint_review]` `tag_prefix` | a text, such as `"sprint/"` | `"sprint/"` | What stands before the name of the sprint in the tag | [Sprint Review](sprints.md#sprint-review) |
| `[wip_limits]` `in_progress` | 0 or more | none | How many items may be In Progress on a machine before a move, start or unblock warns, and before queued items wait | [Capacity and WIP limits](sprints.md#capacity-and-wip-limits), [Items that start by themselves](working-with-agents.md#items-that-start-by-themselves) |
| `[wip_limits]` `review` | 0 or more | none | How many items may be in Review before a move warns | [Capacity and WIP limits](sprints.md#capacity-and-wip-limits) |
| `[wip_limits.machines]` `<name>` | 0 or more | that of `in_progress` | The limit of the machine with this name instead of `in_progress` | [Capacity and WIP limits](sprints.md#capacity-and-wip-limits) |
| `[machines.<name>]` `priority` | 1 to 5 | `3` | Which machines get new items first: 1 is the first and 5 the last | [Which machines get new items](machines.md#which-machines-get-new-items) |
| `[machines.<name>]` `assign` | `true` or `false` | `true` | Whether the machine gets new items | [Which machines get new items](machines.md#which-machines-get-new-items) |
| `[machines.<name>]` `max_difficulty` | `"easy"`, `"medium"` or `"hard"` | none | The hardest items that the machine takes; without it, all | [Which machines get new items](machines.md#which-machines-get-new-items) |
| `[machines.<name>]` `hand_over_after_mins` | 1 or more | none | After how many minutes offline other machines go on with its items; without it, never | [When a machine is offline for too long](machines.md#when-a-machine-is-offline-for-too-long) |
| `[machines.<name>]` `alias` | a name of at most 20 display columns, such as `"Mac mini"` | none | A name to show the machine by on the board, only for display; set it on the main machine for all computers | [Machine aliases](machines.md#machine-aliases); the board and `hub machine` can [set it for you](machines.md#set-an-alias-or-a-colour) |
| `[machines.<name>]` `color` | one of 16 names, such as `"violet"` or `"orange"`, or any colour like `"#a98bfb"` | one that the board gives it | The colour of the machine on the board; set it on the main machine for all computers | [Machine colours](machines.md#machine-colours); the board and `hub machine` can [set it for you](machines.md#set-an-alias-or-a-colour) |
| `[machines.<name>]` `may_change` | `true` or `false` | `false` | Whether the machine may change the boards of this computer; only the main machine looks at it | [Which machines may change a board](machines.md#which-machines-may-change-a-board) |
| `[facilitator]` `enabled` | `true` or `false` | `false` | Whether you get reminders and Escalations | [Facilitator](facilitator-and-notifications.md#facilitator) |
| `[facilitator]` `standup_at` | a local time, such as `"08:45"`, or `"off"` | `"09:00"` | When the daily standup digest comes | [Facilitator](facilitator-and-notifications.md#facilitator) |
| `[facilitator]` `approval_after_mins` | 1 to 10080 | `10` | After how many minutes an agent that is Waiting for Approval is escalated | [Facilitator](facilitator-and-notifications.md#facilitator) |
| `[facilitator]` `impediment_after_hours` | 1 to 720 | `4` | After how many hours an Impediment is escalated | [Facilitator](facilitator-and-notifications.md#facilitator) |
| `[facilitator]` `aging_after_hours` | 0 to 720 | `48` | After how many hours In Progress or in Review you are reminded of an item; with 0, never | [Facilitator](facilitator-and-notifications.md#facilitator) |
| `[facilitator]` `refine_below` | 0 or more | `3` | You are reminded to refine the Backlog when fewer Ready items than this can start; with 0, never | [Facilitator](facilitator-and-notifications.md#facilitator) |
| `[notifications]` `enabled` | `true` or `false` | `false` | Whether a desktop notification tells you that an item needs you | [Notifications](facilitator-and-notifications.md#notifications) |
| `[notifications]` `command` | a program, such as `"my-notifier"` | none | What shows a notification, from a title and a text, instead of `osascript` or `notify-send` | [Notifications](facilitator-and-notifications.md#notifications) |
| `[backup]` `dir` | the path of a directory | none | Where automatic backups go; without it, there are none | [Backup and restore](commands.md#backup-and-restore) |
| `[backup]` `interval_hours` | 1 to 720 | `24` | How many hours are between two of them at least | [Backup and restore](commands.md#backup-and-restore) |
| `[backup]` `keep` | 1 to 100 | `7` | How many of them are kept for each board | [Backup and restore](commands.md#backup-and-restore) |
| `[ui]` `diff_command` | a shell command with placeholders | `"git diff {base}...{branch}"` | What `D` runs to show the changes of an item | [Looking at the changes](review-and-merge.md#looking-at-the-changes) |
| `[ui]` `theme` | `"default"`, `"dark"`, `"light"` or `"mono"` | `"default"` | The colours of the board; the default follows the terminal | [Theme](#theme) |
| `[ui]` `locale` | `"en"` or `"zh"` | `"en"` | The language of the board and of `config list` | [Language](#language) |
| `[ui]` `columns` | a list of these names or some of them, in your order | `["backlog", "ready", "in-progress", "blocked", "review", "done"]` | The columns of the board | [The look of the board](#the-look-of-the-board) |
| `[ui]` `details` | `true` or `false` | `false` | Whether the board opens with the Details panel | [Details](board.md#details) |
| `[ui]` `animations` | `true` or `false` | `true` | Whether cards glide to another column, and a light moves over progress bars | [The look of the board](#the-look-of-the-board) |
| `[ui]` `mouse` | `true` or `false` | `true` | Whether the board can be used with the mouse | [Mouse, undo and refresh](board.md#mouse-undo-and-refresh) |
| `[ui]` `refresh_secs` | 1 to 300 | `10` | After how many seconds the board looks for changes again | [Mouse, undo and refresh](board.md#mouse-undo-and-refresh) |
| `[keys]` `<action>` | one character that no other action has | the key of the action | The key of an action on the board | [Keys](#keys) |
| `[boards.<slug>]` | `workspace_mode`, and what `[worktree]`, `[review]`, `[finalize]`, `[facilitator]`, `[dod]` and `[dor]` have, except `max_running` | what holds for all boards | Other settings for a single board | [Settings for one board](#settings-for-one-board) |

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
- A board of another machine that you have joined has two names: its slug on this computer, which
  `herdr-scrum boards` lists, and the one it has on its main machine. `[boards.<slug>]` under
  either one counts for it, also in `config list --board`. If both set the same field, the field
  under its slug here wins, as for items that the main machine dispatches here; `config list` says
  in which section it found the value.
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
written to `docs/`. Only [`config list`](#see-what-is-set) describes the settings in the
language of the board. Unknown locales fall back to English.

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
