# herdr-scrum

**English** | [简体中文](README.zh-CN.md)

A lightweight personal Scrum board for agent work, built as a [Herdr](https://herdr.dev) plugin.

> Status: **0.3.0 / M12**. SQLite store, item/sprint CLI,
> shared-workspace, per-item and worktree starts, status sync, agent review and
> the finalize gate, Definition of Done and Ready, Sprint Review and Retro,
> the Facilitator, standup/burndown/velocity/cycle reports, badges, `$EDITOR`
> editing, dependencies, hierarchy, archiving, bulk moves, due dates,
> cross-board transfer, import/export, themes, keybindings, localisation,
> prompts to running agents, background sync and automatic backups are working.

## What it does

- Six-column board: Backlog / Ready / In Progress / Blocked / Review / Done
- Sprint timebox, velocity, daily standup, sprint close (unfinished items return to Backlog)
- Link a work item to a Herdr workspace / tab / pane / agent
- Start an item as a tab in the board's shared Herdr workspace + coding agent
  (one workspace per board by default; `per-item` creates a dedicated
  workspace per item and `worktree` gives each item its own Git checkout)
- Agents report finished work with a summary, and an item whose agent merely
  stopped is marked as such
- Agent status flows back to the board as soon as it changes, even while the
  board is closed, but **Done requires human confirmation** by default. Optionally request an independent agent review at Review; an
  approved verdict can still require the human, or `review.auto_done` can
  accept it without one.
- Optional Automatic Review (`[review] auto`): as soon as an agent reports, the
  Definition of Done checks run and an independent agent reviews the item. What is
  not accepted goes back to its agent, up to `max_rework` times; you start items and
  accept them. With `auto_done` as well, an approved item is accepted and merged
  without you
- See what an item changed, with the diff tool of your choice, before you accept it
- Reviewers and agents leave suggestions and known limitations as follow-ups; you put them
  into the Product Backlog or dismiss them
- Optional finalize gate on Review → Done: a configured agent tests the
  worktree branch together with its Base Branch, then the CLI merges it, removes
  the worktree, moves the item to Done, deletes the merged branch, and closes the
  implementation workspace/tab/agent.
- Pane metadata badges per tab, plus a workspace-level summary, so task state
  is visible in the Herdr sidebar
- CLI with `--json`, so agents can create and move work items too

## Requirements

- Herdr `>= 0.9.5`
- Rust `1.89+` (Herdr builds the plugin from source)
- macOS or Linux

## Install

herdr-scrum is available through the Herdr plugin marketplace. Install it with:

```bash
herdr plugin install maybewaityou/herdr-scrum --yes
```

`--yes` (short `-y`) accepts the install confirmation without prompting, which
is handy in scripts and agent workflows; add `--ref vX.Y.Z` to pin a release.
Herdr builds the plugin from source with the manifest's `[[build]]` (there is
no skip-build option), and `herdr plugin update` upgrades GitHub-installed
plugins later.

Herdr does not put plugins on `PATH`. To call the CLI as `herdr-scrum`, link the
installed build once (`~/.local/bin` has to be on your `PATH`):

```bash
ln -s "$(herdr plugin list --plugin maybewaityou.scrum --json |
  jq -r '.result.plugins[0].plugin_root')/target/release/herdr-scrum" ~/.local/bin/
```

Every `herdr plugin update` installs into a new directory and then moves this
link along. The [background timer](#background-timer) follows an update as well.
Before you uninstall the plugin, remove that timer with `herdr-scrum watch uninstall`.

To see whether an update has arrived, run `herdr-scrum --version`. It shows the commit
that the build was made from, such as `herdr-scrum 0.3.0 (6f2e672)`, and `doctor` starts
with the same line. `herdr plugin list` shows the commit that Herdr installed. A build
from sources without Git information shows only the number, and a debug build shows
`(debug)` instead of the commit.

### Going back to an older version

A new version may change the database schema, and an older version may not work
with the result. The first command of the new version therefore backs up the
database before it upgrades it. If the backup fails, for example because the disk
is full, the database stays as it is and the command says why.

The backups are complete SQLite files next to `scrum.db` in the state directory
(`herdr-scrum doctor` prints its path). `scrum-v20-20261226-153000.db` has schema
v20 and was made on 2026-12-26 at 15:30:00 UTC. The newest three are kept; rename
one to keep it for longer. The [changelog](CHANGELOG.md) says which release
introduced which schema.

To go back, for example to 0.3.0 with schema v20:

1. Close the board, stop every `herdr-scrum sync --watch` and run
   `herdr-scrum watch uninstall`: the background timer would upgrade the database
   again within a minute. Let no agent use the board until you are done.
2. Install the old version first. The new one would upgrade the backup again:

   ```bash
   herdr plugin install maybewaityou/herdr-scrum --ref v0.3.0 --yes
   ```

3. Put the backup in place of the database. `scrum.db-wal` and `scrum.db-shm`
   belong to the upgraded database and have to go with it:

   ```bash
   cd ~/.local/state/herdr/plugins/maybewaityou.scrum
   mkdir upgraded && mv scrum.db* upgraded/
   cp scrum-v20-20261226-153000.db scrum.db
   ```

Changes made after the upgrade are only in `upgraded/`. Delete it once you no
longer need them.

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

A debug build (`cargo run`) refuses to open your real board, because opening it
migrates the database schema. Give it a temporary one:

```bash
T=$(mktemp -d) && mkdir "$T/state" "$T/config"
HERDR_PLUGIN_STATE_DIR="$T/state" HERDR_PLUGIN_CONFIG_DIR="$T/config" cargo run -- board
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

[[keys.command]]
key = "prefix+alt+t"
type = "plugin_action"
command = "maybewaityou.scrum.standup"
description = "Scrum standup"
```

`prefix+s` is intentionally avoided because the author's Herdr config uses it
for `settings`. You can always open the board with:

```bash
herdr plugin action invoke maybewaityou.scrum.board
```

Each board opens in one overlay pane, and that pane follows you: while it is open,
the shortcut brings it to the pane you are in, also in another tab or workspace,
with everything you have typed or selected. The tab it leaves looks as it did
before. `q` takes you back to the pane where you pressed the shortcut, and zooms
it again if it was zoomed. If Herdr cannot move the pane, the shortcut takes you to
the board instead. When an item's tab or workspace is closed, for example after
its merge, a board in there moves to a tab of its own first.

A plugin update does not restart a board that is open; it goes on with the old
version. From its next refresh on, the frame below the status line says that there
is a new version: press `q` and open the board again when nothing in it is
unfinished. The shortcut alone only moves the old one.

## Commands

The global `--board <slug|id>` selects a board; without it you get the board of the
repository you are in, which is created on first use. Commands that only read, such as
`item list`, and dry runs create neither a board nor the database.

- Repositories are told apart by their path. Of two with the folder name `api`, the
  first gets the slug `api` and the next one `api-2`. A name without any ASCII letter
  or digit, such as a Chinese one, gives `default`, `default-2` and so on, while the
  board itself shows the name of the folder. `herdr-scrum boards` lists them all, and
  how each of them stands; so does [`o` on the board](#all-boards).
- When you move a repository, its board follows, and the first command there says so
  in one line, also if you select the board with `--board` or `default_board`. It goes
  by the exact folder name, so a renamed folder gets a new board. An archived board
  does not follow.
- `boards` and `doctor` mark the boards whose directory no longer exists.

```bash
# Board (press ? for the full key binding reference · q quit · hjkl nav ·
#        y your turn · o all boards · n new · s start · f focus · v review ·
#        D diff · m move · d done · / filter · r reload)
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
herdr-scrum item move S-1 review --summary "Added a retry; tests pass"   # Completion Report
herdr-scrum item move S-1 review --summary-file -   # read the summary from stdin
herdr-scrum item move S-1 review --summary "..." --follow-up "Uploads above 1 GB are slow"
herdr-scrum item check S-1              # run the Definition of Done checks in Review
herdr-scrum item move S-1 done
herdr-scrum item block S-1 --reason "need API key"
herdr-scrum item unblock S-1

# Independent agent review (human-requested; see "Agent review" below)
herdr-scrum item review start S-1 --agent claude
herdr-scrum item review show S-1
# The reviewer agent records its own verdict with the token from its brief:
herdr-scrum item review finish S-1 --verdict approved --note "tests pass" \
  --criteria-json '[{"index":1,"met":true,"note":"tested by hand"}]' --token <token>
herdr-scrum item review cancel S-1

# Follow-ups: what agents left for later (see "Follow-ups" below)
herdr-scrum follow-up list              # --all includes those you have dealt with
herdr-scrum follow-up file 3            # put it into the Product Backlog
herdr-scrum follow-up dismiss 4

# Review -> Done finalization (when [finalize] is configured)
herdr-scrum item move S-1 done          # starts the finalizer agent, item stays Review
herdr-scrum item finalize show S-1
herdr-scrum item move S-1 done --force  # skip merge/cleanup and accept immediately

# Dependencies: S-2 waits for S-1
herdr-scrum item depend S-2 --on S-1
herdr-scrum item undepend S-2 --on S-1
herdr-scrum item list --ready            # Ready items with no open blockers
herdr-scrum item move S-2 in-progress --force   # override the guard

# Bulk move (one transaction) and manual order within a priority group
herdr-scrum item move --to ready --key S-1 --key S-2
herdr-scrum item rank S-2 --top
herdr-scrum item rank S-2 --after S-1

# Filters: kind, label (repeatable), priority, full-text, limit
herdr-scrum item list --kind bug --label api --priority 2 --text timeout --limit 20
herdr-scrum item list --overdue

# Due date and time tracking (dates are YYYY-MM-DD, time is minutes)
herdr-scrum item new "Ship it" --due 2027-01-15 --estimate 90 --spent 30
herdr-scrum item edit S-1 --due 2027-02-01 --estimate 120
herdr-scrum item edit S-1 --clear-due --clear-estimate --clear-spent

# Copy or move an item to another board
herdr-scrum item transfer S-1 --to-board other-project --copy
herdr-scrum item transfer S-1 --to-board other-project

# Soft archive hides an item without deleting its history
herdr-scrum item archive S-1
herdr-scrum item unarchive S-1
herdr-scrum item list --include-archived

# Edit fields, or open $EDITOR with no flags
herdr-scrum item edit S-1 --title "New title" --points 5 --priority 1
herdr-scrum item edit S-1 --external-ref github:owner/repo#123
herdr-scrum item edit S-1          # opens $VISUAL / $EDITOR / vi

# Parent / subtask hierarchy (any item may be a parent)
herdr-scrum item new "Add pagination" --parent S-3
herdr-scrum item edit S-4 --parent S-3
herdr-scrum item edit S-4 --clear-parent

# Start a Ready item as a tab + agent (dry-run first)
herdr-scrum item start S-1 --agent claude --dry-run
herdr-scrum item start S-1 --agent claude
# Start several items at once, one agent each
herdr-scrum item start S-1 S-2 S-3
# Native agent args go after `--`; repeat --agent-arg for more than one
herdr-scrum item start S-1 --agent claude --agent-arg --dangerously-skip-permissions

# Return a Review item for Rework: status, message to the agent and history in one
herdr-scrum item rework S-1 "The retry has no test."
herdr-scrum item rework S-1 --from-file -   # read the reason from stdin

# Send a prompt to the item's linked agent
herdr-scrum item prompt S-1 "Please add a regression test for the timeout."
herdr-scrum item prompt S-1 --from-file review-notes.md
# Also record the agent's recent terminal output as an event
herdr-scrum item prompt S-1 "Run the full suite." --capture

# Jump in Herdr to the agent working on an item, or to its tab or worktree
herdr-scrum item focus S-1

# Manual link / unlink
herdr-scrum item link S-1 --workspace w1 --tab w1:t2 --pane w1:p2 --agent reviewer
herdr-scrum item unlink S-1

# Sprints
herdr-scrum sprint start --name sprint-1 --days 14 --goal "ship M1" --capacity 20
herdr-scrum sprint schedule --name sprint-2 --days 14 --goal "next up" --capacity 20
herdr-scrum sprint start --from-planned sprint-2
herdr-scrum sprint edit --name sprint-1-renamed --days 10 --goal "new goal" --capacity 16
herdr-scrum sprint current      # also shows last velocity and the next planned sprint
herdr-scrum sprint close --goal-met partial --goal-note "export slipped"
herdr-scrum sprint cancel --reason "priorities changed"   # not counted in velocity

# Preview, then create a sprint from a JSON plan written by an agent
herdr-scrum plan --from plan.json --doc docs/requirements/feature.md --dry-run --json
herdr-scrum plan --from plan.json --doc docs/requirements/feature.md
# Append new and reused backlog items to the active sprint
herdr-scrum plan --from plan.json --mode append --dry-run --json
herdr-scrum plan --from plan.json --mode append

# List or show requirements documents saved from accepted plans
herdr-scrum requirements list --json
herdr-scrum requirements show sprint-2026-12-10

# Standup report (Markdown, optional file)
herdr-scrum standup
herdr-scrum standup --since 48h --out standup.md
herdr-scrum standup --json

# Daily point snapshots and burndown (defaults to the active sprint)
herdr-scrum report snapshot
herdr-scrum report burndown
herdr-scrum report burndown --sprint sprint-1 --format json --out burndown.json

# Cumulative flow: item count per status per day
herdr-scrum report cfd
herdr-scrum report cfd --sprint sprint-1 --format json --out cfd.json

# Velocity, lead time and cycle time
herdr-scrum report velocity --last 5
herdr-scrum report cycle --format json
herdr-scrum report aging --hours 48 --stale          # in-flight work sitting too long
herdr-scrum report impediments --sprint sprint-1     # blocked periods, reasons, durations

# Retrospective (docs/retro/<sprint>.md) and tracked action items
herdr-scrum retro write --draft      # the planner drafts the notes, you edit them
herdr-scrum retro write --sprint sprint-1
herdr-scrum retro write --sprint sprint-1 --force --edit
herdr-scrum retro add-action --sprint sprint-1 "Keep PRs under 300 lines"
herdr-scrum retro actions            # open improvements (--all for history)

# Sprint Review: Increment summary (docs/review/<sprint>.md) + feedback items
herdr-scrum sprint review --feedback "Export to CSV" --feedback "Faster search"
herdr-scrum sprint review --sprint sprint-1 --print
# The `standup` plugin action opens the same report in a popup.

# Sync agent states and refresh workspace/pane badges
herdr-scrum sync --json
# Keep syncing without the TUI open; notify when an item needs you and capture output
herdr-scrum sync --watch --interval 10s --notify --capture
# Have launchd or systemd sync every board once a minute and run the Facilitator
herdr-scrum watch install
herdr-scrum watch status        # does it work, and when did it last run? (--json)
herdr-scrum watch uninstall
# The same for as long as this command runs
herdr-scrum sync --watch --all-boards
herdr-scrum badges

# Export the board
herdr-scrum export --format md
herdr-scrum export --format json --out board.json
herdr-scrum export --format csv --out board.csv
herdr-scrum export --format html --out board.html
herdr-scrum export --format json --include-events

# Import backlog items
herdr-scrum import markdown --from checklist.md --dry-run
herdr-scrum import github --repo owner/name --label scrum --dry-run
herdr-scrum import github --repo owner/name --label scrum

# Write a versioned full-board backup (includes sprint and event history)
herdr-scrum backup --out board-backup.json

# Restore into a brand-new board (slug must not exist yet)
herdr-scrum restore --from board-backup.json --as-slug demo-restored --repo-root "$PWD"

# Diagnostics and board metadata
herdr-scrum boards                              # with sprint, progress and what waits for you
herdr-scrum boards --archived
herdr-scrum boards rename "我的新项目"          # or --board demo
herdr-scrum boards archive demo                 # hide from repo auto-resolution
herdr-scrum boards unarchive demo
herdr-scrum doctor
```

`item new` joins the active sprint by default (`--sprint auto`); use
`--sprint backlog` to keep an item in the product backlog. `sprint close`
returns unfinished sprint items to the backlog and records velocity. Archived
unfinished items are left archived (with their sprint and status intact) and
reported separately instead of being reopened.

### Plan a sprint from a file

`plan` is the agent-facing counterpart of the TUI planner. It reuses the same
validation and the same single-transaction creation, but the plan is a JSON
file instead of a chat:

```json
{
  "goal": "ship the feature",
  "days": 14,
  "items": [
    {
      "title": "Implement the API",
      "kind": "story",
      "priority": 1,
      "points": 3,
      "labels": ["api"],
      "description": "What to do",
      "acceptance": "- How to verify it\n- One list item per criterion",
      "existing_key": null
    }
  ]
}
```

- `--from <FILE|->` reads the plan; `-` reads stdin.
- `--doc <FILE>` attaches a Markdown requirements document and saves it to
  `docs/requirements/<sprint-name>.md`. The plan's inline `requirements` field
  is the alternative; passing both is an error. The path is stored on the
  sprint, and `requirements list` marks it `linked`.
- `--mode new` (default) starts a new sprint; `--mode append` adds the plan to
  the active sprint instead, without creating another sprint.
- Set `"existing_key": "S-3"` to pull an existing backlog item into the sprint
  instead of duplicating it. Unknown keys abort the whole plan; Done and
  Cancelled items cannot be reused.
- `--dry-run` validates and prints the preview without writing anything,
  including which items would be reused.
- Without `--dry-run`, the document is written first, then the sprint and every
  item are created in one SQLite transaction. New mode rejects an active
  sprint; append mode requires one.
- `--name` defaults to `sprint-YYYY-MM-DD`; `--days` overrides the plan's
  `days`.

A board without any item says in its middle how to begin: `n` creates an item, `G` plans a
sprint with the [planner](#sprint-planner) and `?` shows all keys. It names the keys that
you have set under `[keys]`, and is gone once the board has its first item.

The board opens with the **Current work**: every unfinished item, and the done
and cancelled items of the active sprint. It follows when a sprint closes or
starts, also from the CLI or another board. Between sprints it leaves out only
what finished sprints completed or cancelled, so a board that never uses sprints
shows every item. The header names the view.

The header also says how much of the sprint is done, and how long it still runs:
`12/40pt · 3d left`. That is the active sprint, or the one you are viewing; for a past
one it is what it came to when it ended. The points are those of the burndown and of
`sprint close`: a cancelled item does not count, nor does an archived one unless it is
done. A sprint without any points counts its items instead, such as `3/5 items`. If the
window is too narrow for everything, the dates of the sprint go first, then the Product
Goal, and then the names of the board and the sprint.

The Backlog column has the items that are not in a sprint yet. An item in the
active sprint stays there until it is Ready; its card says `this sprint`.

The Done column has the items completed last on top. The columns before it go by
priority, and `[` / `]` move an item within its priority.

A card shows what you need to scan the board; the details have the rest:

```
S-5 ◎ 5pt·P1·12m      key, marks, points, priority and time
  Sync as soon as     title, on at most two lines
  an agent change…
  ⚠ needs you         what needs you comes first
  ● working           status of its agent
  due 2026-12-31      checks, review, merge, due date
```

The marks are `✓` for a marked item, `⛓` for one that waits for unfinished items and
`◎` for one that serves the Sprint Goal.

The time, such as `12m`, `3h` or `2d`, is on the cards in In Progress, Blocked and Review.
It says for how long the current step has gone on, so that an agent that may be stuck and
an item that has waited for a day stand out. It counts from the last change of the status,
or from the start of the checks, the review or the merge while one of them is under way.
It goes on by itself.

A narrow column shortens the first line, to `5·P1·12m`. If that does not fit either, the
time is left out, and then the points. In its title a narrow column shortens the status and
keeps the number of items: `In Pr… (12)`.

A column that is too long for the screen has the number of items out of sight in its
lower border: `↑ 2  ↓ 13` means two above and thirteen below. It scrolls by whole cards,
and only when the selected card would leave the screen. A refresh keeps the same cards in
view and the same item selected; a column that is at its top stays there and shows what is
new. When you leave a column with `h` or `l` and return, the item you had selected there is
selected again, or one near it if it has left the column.

<a id="your-turn"></a>
While items wait for you, the header starts with their number, such as
`⚠ your turn: 3 (y)`. It counts the whole board, also what is off the screen, hidden by
the filter or not in the sprint you are viewing. `y` selects the next of them, in the
order of the columns, and goes back to the first after the last. If the filter hides
that item, the filter is cleared; if the view lacks one, the board goes back to *Current
work*. An item counts while

- it waits for you to accept it, or its review or merge ended without that,
- its agent ran `item block`, or stopped without a report,
- Automatic Review or Automatic Acceptance stopped and left it to you, or
- its agent, Reviewer or Finalizer is Waiting for Approval, from the first moment.

These are the rules for [notifications](#notifications), but the number needs no
setting, and an item counts until you have dealt with it, however long that takes. What
somebody is at work on does not count, and neither does an item that you blocked or moved
to Review yourself. If you cancel a review or a merge, the item waits for you as before.

<a id="all-boards"></a>
`o` lists all your boards, apart from archived ones:

```text
╭ Boards · 1/3 ────────────────────────────────────────────────────────╮
│▸ billing-service  ⚠ your turn: 2                                     │
│    invoices · 8/29pt · 4d left · In Progress 1 · Blocked 1           │
│  herdr-scrum  •                                                      │
│    sprint-12 · 12/40pt · 3d left · In Progress 3 · Blocked 0         │
│  website                                                             │
│    no active sprint · In Progress 0 · Blocked 0                      │
╰──────────────────────────────────────────────────────────────────────╯
```

These are the numbers that each board shows once it is open. Boards with something for you
come first, and `•` marks the one you are on. Enter changes to the selected board, Esc
stays. When something waits for you on another board, the header says how many items do,
such as `other boards: 2 (o)`.

- The change happens in the same pane, and settings under `[boards.<slug>]` apply to the
  board you are on. The shortcut in the repository of the new board now brings this pane,
  and in that of the old one it opens another. If two panes show the same board, it takes
  the one in your tab, if there is one.
- Each board keeps its filter, marks, selection and drafts until you quit.
- A start, merge or message that is under way goes on. The status line says so, such as
  `api: starting S-1`, and then `api: a result waits`. You read the result on the board
  that it belongs to, once you are back there. If you quit before it is done, that is the
  same as quitting on that board.
- Only the board on the screen looks after its agents. The others are like closed boards:
  what their agents do arrives through the plugin's event hook, and Automatic Review goes
  on there with the [background timer](#background-timer).

The board can run the whole sprint loop without the CLI:

- `S` opens the sprint form: days, goal and a **start now / plan only** mode.
  When a sprint is already active the form defaults to plan only; Enter on
  `[ Start sprint ]` or `[ Schedule sprint ]` submits
- `E` edits the active sprint, or the planned one you are viewing (name, days,
  goal)
- `X` asks for confirmation, then closes the sprint (shows done points, how
  many unfinished items return to the backlog, and how many stay archived)
- `P` toggles the selected item between the active sprint and the backlog. With
  marked items it moves [all of them](#marked-items)
- `a` chooses what the selected item [depends on](#dependencies)
- `V` chooses what the board shows: **Current work**, **All items** or one
  sprint (newest first). ↑/↓ selects, Enter switches, Esc closes. The board stays
  with your choice until you choose again or start a sprint on it. Closed sprints
  are read-only
- `G` opens the sprint planner (see below)

### Sprint planner

`G` opens a full-screen, multi-turn requirements chat. Type what the sprint
should achieve; the assistant asks clarifying questions. When the requirements
are clear, press `Ctrl+G`: the assistant is asked for a strict JSON plan, and a
preview opens with the goal, timebox and work items.

- `y` / Enter starts the sprint and creates every item in **one SQLite
  transaction**, so a bad plan cannot leave an empty sprint behind
- `n` / Esc returns to the conversation to refine it
- `Ctrl+L` clears the whole conversation and starts a fresh headless session
- Esc closes the planner but keeps the conversation; `G` reopens it. A message
  that you have not sent yet is discarded, so Esc [asks first](#esc-in-a-form)

The planner refuses to generate while a sprint is already active; close it
with `X` first. It does not start Herdr agents: each turn runs the selected
headless planner with the conversation, the board metadata, the unsprinted
backlog, and (when installed) the text of the adopted workflow skill, with
write-capable tools disabled. When the plan sets an item's `existing_key`,
accepting the preview moves that backlog item into the new sprint instead of
creating a duplicate.

#### Requirements workflow skills

When a planner turn starts it checks whether [`mattpocock/skills`][matt-skills] or
[`superpowers`][superpowers] is installed and, when it is, embeds that set's
requirements workflow in the system prompt (the interviewer from `grilling`,
the spec template from `to-spec`, or `brainstorming`'s design conversation).
When both are installed, **Matt Pocock's skills win**. Detection looks at
`~/.claude/skills`, `~/.agents/skills`, and every plugin listed in
`~/.claude/plugins/installed_plugins.json` (honouring `CLAUDE_CONFIG_DIR`).

With a workflow active, the final JSON also contains a `requirements` field:
the complete Markdown requirements document. Accepting the plan writes it to
`docs/requirements/<sprint-name>.md` in the board's repository (an existing
file gets a `-2`, `-3`, … suffix). The document is written before the sprint
transaction; if it cannot be saved, the preview stays open so you can fix the
problem and retry. Each backend runs without write-capable tools (`pi`/`omp`
use `--no-tools`, Claude Code uses `--tools ""`, Codex uses
`--sandbox read-only`); the app writes the document.

Set `skills` to `"auto"` (default), `"mattpocock"`, `"superpowers"`, or
`"off"` to override detection:

```toml
[sprint_planner]
backend = "pi"      # pi | claude | codex | omp
timeout_secs = 180
skills = "auto"
```

`backend` selects a built-in preset; the default is `pi` in headless print
mode. The planner keeps multi-turn memory by passing `{session}` (a lowercase
UUID v4) to the backend, so clearing the chat (`Ctrl+L`) starts a new UUID.

| Backend | Command | Session strategy |
| --- | --- | --- |
| `pi` | `pi -p` | `--session-id` (create or open) |
| `claude` | `claude -p` | `--session-id` on the first turn, `--resume` afterwards |
| `codex` | `codex exec` | `codex exec` on the first turn, `codex exec resume <id>` afterwards |
| `omp` | `omp -p` | `--session-id` (create or open) |

Claude Code and Codex need a little state under the plugin state directory to
remember whether the conversation has started and, for Codex, its thread id.
Oh My Pi accepts only lowercase UUID session ids, which is why the planner uses
UUID v4 ids. The selected CLI must be installed and logged in. The presets are
tested with pi 1.9.0, Claude Code 2.1.341, Codex CLI 0.175.0 and Oh My Pi
19.4.10.

For another headless command, omit `backend` and set `command`/`args`;
`{session}`, `{system}` and `{cwd}` are expanded in `args`, and the user's
message is always appended as the last argument. `backend` takes precedence
when both are present.

[matt-skills]: https://github.com/mattpocock/skills
[superpowers]: https://github.com/obra/superpowers

`item start` requires a **Ready** item on a repo-backed board. In the default
`shared` mode it binds the board to one Herdr workspace named
`<board name> · scrum`, opens a tab for the item (labelled `[S-12] title`),
starts the agent in that tab, sends the generated task brief, and links the
item to the workspace/tab/pane/agent. In `herdr agent list` the agent is called
`scrum-<board-slug>-s-12`; its reviewer and finalizer start with `review-` and
`finalize-` (a slug that does not fit into Herdr's 32 characters is shortened).
Later starts reuse the same workspace and open another tab, so all of a
project's agents live together. When the workspace is created, its root tab is
renamed and used for the first item instead of leaving an empty tab behind. If
the shared workspace was closed, the next start recreates it; a concurrent first
start is resolved atomically through SQLite (the loser closes its duplicate
workspace).

Set `workspace_mode = "per-item"` in the plugin config to keep the old
behaviour: every start creates a dedicated workspace and no tab is tracked
separately.

Set `workspace_mode = "worktree"` to give every item an isolated Git checkout.
The first start creates (or checks out) a branch named
`scrum/<board-slug>/<item-key>`, opens the worktree as a dedicated Herdr
workspace grouped with the repository workspace, and runs the agent there; the
task brief's `{repo_root}` points at the worktree path. Restarting the same
item reuses its worktree by branch instead of creating another checkout, and a
failed start only closes the Herdr tab/workspace — the checkout and any
uncommitted work are left on disk. With `[finalize] agent` configured, the
Review → Done gate removes the worktree and the item's branch after the merge.
Otherwise this mode never removes either: finish with `herdr worktree remove
--workspace <id>` (or `git worktree remove <path>`) and `git branch -d <branch>`
once the work is merged.
Inside a worktree, `herdr-scrum` and the board shortcut use the board of the main
checkout. Only if there is none, or if the worktree already has a board of its own
from an earlier version, do they use one named after the worktree; archive that one
with `herdr-scrum boards archive <slug>` to get the repository's board. If the
board's `repo_root` is not inside a Git work tree (for example a workspace
directory holding several repositories), the start falls back to the default
`shared` mode and reports a warning instead of failing.

A new item branch is cut from the item's **Base Branch**, whatever the main
checkout is on: `[boards.<slug>.worktree] base_branch`, else the global
`[worktree] base_branch`, else the branch of the main checkout. The start
records it on the item, and the reviewer's diff and the finalize merge use the
recorded branch, so changing the setting only affects items started later. A
restart keeps it for as long as the item's branch exists. `item show` and the
TUI details show it. The start is refused if the branch does not exist locally,
or if none is configured and the main checkout is on a detached HEAD. In
`shared` and `per-item` mode there is no Base Branch, because nothing is merged.

A new worktree holds only what Git tracks, so `.env` or `node_modules` would be
missing. Two things prepare it before the agent starts:

1. If the root of the main checkout has a `.worktreeinclude`, the files that it
   names **and** that Git ignores are copied from there. It uses the syntax of
   `.gitignore`:

   ```gitignore
   .env*
   !.env.example
   node_modules/
   ```

   Whatever exists in the worktree already is left alone. Symbolic links stay
   links, and Git repositories inside the checkout are skipped. A file that the
   item's branch does not ignore is not copied, because the agent could commit
   it; the start names it in a warning.
2. The `[worktree] setup` command (for example `pnpm install`) runs with `sh` in
   the worktree, and finds the programs that [your shell finds](#path-of-setup-and-checks).

If either step fails, or takes longer than `setup_timeout_secs` (default 600), no
agent is started and the item stays in Ready. The error ends with the last output
of the command, and the item's history keeps it as a `preparation_failed` event.
Every start runs both steps again, so once the cause is gone, just start the item
again; the command should therefore cope with a worktree that is already set up.
A setup that is cut short, by the timeout, Ctrl-C or quitting the TUI, is stopped
together with everything it started. The reviewer and the finalizer use the
worktree as they find it.

<a id="path-of-setup-and-checks"></a>
**Which `PATH` the setup and the [Definition of Done](#definition-of-done) checks use.**
In a terminal, and in the tabs of Automatic Review, it is the `PATH` you have there,
including what `nvm use` or a virtual environment has changed. A board that you open
in Herdr is started by the Herdr server, whose `PATH` often lacks nvm, bun or
Homebrew. So there, and in the plugin's hooks, they use the `PATH` of your shell:

- herdr-scrum starts `$SHELL` once as a login and interactive shell, when the first
  setup or check needs it, and takes over its `PATH` and nothing else. zsh, bash and
  fish work. After a change to your startup files, quit the board with `q` and open it
  again.
- That shell has no terminal, so what your startup files print is not shown, and a
  question in them gets no answer. It is stopped with all it started once its `PATH` is
  known, or after 10 seconds.
- If there is no answer, or `$SHELL` is not set, they use the `PATH` of the Herdr
  server. When a command then fails, its output ends with a line that says so.

In `worktree` mode the reviewer diff and the finalize merge are based on
commits, so the built-in task brief asks the agent to commit its work on the
item's branch; moving a worktree item into Review prints a warning when its
checkout still has uncommitted changes (the move is not blocked), and the
review brief asks the reviewer to check `git status` / `git diff HEAD` as well.
In `shared` and `per-item` mode the reviewer inspects the working tree and
finalize has no branch to merge, so the brief does not require a commit. If you
do commit there, stage only the item's files, because the checkout may contain
another item's in-flight changes.

Use `--dry-run` to inspect the prompt and labels without changing anything.
Moving an item back to Ready (or Backlog/Cancelled) clears its link; in shared
mode the managed tab is also closed. A stale link whose agent no longer exists
is cleared automatically instead of blocking the next start. In the TUI the
Agent field is a dropdown of herdr's supported kinds: Enter/Space
opens it, ↑/↓ or j/k selects, Enter confirms. A `default_agent_kind` that is not
in the built-in list is still offered first so custom values stay selectable.

The TUI runs real starts on a worker thread: the start dialog closes as soon as
you press Start, the board stays responsive while the worktree is prepared and
herdr boots the agent, and the header shows `starting S-1` until the link lands.
The card and the details show the current step and for how long it has been
running, such as `running setup… 42s`; the CLI prints each step to stderr.
Pressing Start again for an item that is already starting is ignored, and the
SQLite link step rejects a second start as a final guard. If you edit the item
during the setup, the agent gets the new text; if you move it out of Ready, no
agent starts.

To start several items at once, mark them with `Space` and press `s`, or pass
several keys to `item start`. The agents start in parallel and get the same agent
kind; use `worktree` mode so that they do not edit the same checkout. Every item
must be Ready with its dependencies finished: otherwise nothing starts and the
error names each item in the way. After that the starts are independent. A
failed one stays in Ready while the others run, the TUI lists it in the status
line, and the CLI exits non-zero.

Herdr supports kind-specific native agent arguments. Configure them per kind in
the plugin config (`$HERDR_PLUGIN_CONFIG_DIR/config.toml`, normally
`~/.config/herdr/plugins/config/maybewaityou.scrum/config.toml`) to apply them
to every start, including the TUI `s` flow:

```toml
default_agent_kind = "claude"
workspace_mode = "shared"   # shared | per-item | worktree
agent_language = "en"       # briefs and agent replies: en | zh | any language name

[agent_args]
claude = ["--dangerously-skip-permissions"]
```

`--agent-arg` on the CLI overrides the configured list for that start. Note
that a shell function such as `cc () { claude "$@" --dangerously-skip-permissions; }`
is not an executable, so herdr cannot launch it by name; the `agent_args`
equivalent is what makes `cc`-style launches work.

`agent_language` controls the language of every agent-facing brief (`item
start`, `item review start`, and the finalize gate) and asks the agent to
narrate, write `--note` text, and summarize in that language. `en` (default)
and `zh` use built-in localized briefs; any other non-empty value (for example
`"Japanese"`) keeps the English brief and appends an explicit instruction to
answer in that language. Commands, code, identifiers, and command output are
left untouched. This setting is independent of `[ui] locale`, which only
localizes the TUI. A custom `[start] prompt_template` remains authoritative but
still gets the language instruction appended.

The task brief is built from a template. Set inline text or a file (not both)
in `[start]`; unknown placeholders are kept as-is and `doctor` lists them:

```toml
[start]
# prompt_template = "Working on {key}: {title}\n\n{description}"
# prompt_template_file = "/absolute/path/to/brief.md"
```

Placeholders: `{key}`, `{title}`, `{kind}`, `{priority}`, `{points}`,
`{repo_root}`, `{description}`, `{acceptance}`, `{rework_reasons}` (why the item
was returned from Review so far, empty if it never was, see [Rework](#rework)),
`{definition_of_done}` (see [Definition of Done](#definition-of-done)),
`{commit_instructions}` (a commit step in `worktree` mode, empty in `shared`
and `per-item`), and `{report_instructions}` (the commands to report completion
or a blocker, see [Completion Report](#completion-report)). A custom `worktree`
brief that omits `{commit_instructions}` still gets the commit step appended, so
the finalize merge cannot silently miss uncommitted work;
`{rework_reasons}` and `{report_instructions}` are appended to every brief that
omits them. Unset fields render as `(none)`. The built-in template is used when
neither field is set.

An agent review is human-confirmed by default. `[review] agent` selects the
reviewer kind pre-selected by the TUI `v` form and `item review start`; it
falls back to `default_agent_kind`, then `claude`, and the dropdown can still
override it per review. Enable direct acceptance only when you want an approved
verdict to move the item to Done:

```toml
[review]
agent = "codex"     # default reviewer; falls back to default_agent_kind, then claude
auto = false        # true: check, review and return reported items without you (Automatic Review)
max_rework = 2      # how often in a row Automatic Review may return an item
auto_done = false   # true: accept what a Reviewer approves without you (Automatic Acceptance)

[worktree]
# base_branch = "main"  # new worktrees start here and merge back; default: the main checkout's current branch
# setup = "pnpm install"     # runs in the worktree before every agent start
# setup_timeout_secs = 600   # also limits copying the files in .worktreeinclude

[finalize]
# agent = "claude"   # unset: Done is immediate; set: test/merge/cleanup before Done
# merge_args = ["--no-ff"]  # default; for the `git merge` into the Base Branch
```

When `[finalize] agent` is set, the Done gate runs after the human accepts the
item, or after an approval that `auto_done` accepts. The finalizer never decides
that itself; it only performs the tests, merge and cleanup that follow.

### Board overrides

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
  replace the global section as a whole.
- An empty string goes back to the default instead of the global value:
  `agent = ""` under `finalize` turns the gate off, `setup = ""` under `worktree`
  turns the setup off, and `base_branch = ""` means the main checkout's current
  branch when an item starts.
- `base_branch` used to be in `[finalize]` and still works there, globally and
  per board. If both sections set it, `[worktree]` wins; a board's setting always
  wins over a global one.
- `doctor` warns about an override whose slug matches no board.

### When an agent asks something at its start

An agent can have a question of its own before it takes any work. Codex, for example,
asks whether you trust the folder the first time it runs in a repository. Only you
answer that: the brief is not sent, and the board stops with a message such as:

> S-1 needs you: the Reviewer codex is Waiting for Approval in ~/work/demo; answer it
> (`f` on the board), then start the review again (`v`)

1. Press `f` on the item, or run `herdr-scrum item focus S-1`, to get to the agent,
   whose tab is still open. Answer it there.
2. Start it again with the key in the message. That closes the old tab and starts a new
   agent, which gets the brief:

| Who asked | The item stays in | Start it again |
|---|---|---|
| The Reviewer, also that of [Automatic Review](#automatic-review) | Review | `v`, or `item review start S-1` |
| The Developer Agent of an item you started | Ready | `s`, or `item start S-1` |
| A new Developer Agent for a [Rework](#rework) | Review | `w`, or `item rework S-1 "reason"` |
| The Finalizer | Review | `d`, or `item move S-1 done` |

Codex remembers its answer for the whole repository, including the worktrees of all its
items, so this happens once per repository. The item's history keeps the message. You
are only [notified](#notifications) when nobody had asked for the agent just then, as
with Automatic Review; otherwise the command or the board shows it.

To notice such a question, every start watches a new agent for five more seconds before
it sends the brief. When an agent does not start for another reason, the message says
which, and its tab is closed.

### Completion Report

An agent that stops is not necessarily finished: it may be asking a question. The
task brief therefore asks it to say so. Its last step is

```bash
herdr-scrum --board my-repo item move S-12 review --summary "Added a retry; tests pass"
```

which moves the item to Review and stores the summary (`--summary-file FILE`, or
`-` for stdin, for longer ones). `item show`, the TUI details and the review brief
show this Completion Report. An agent that is stuck runs `item block S-12
--reason "..."` before it asks, and `item unblock S-12` once it has its answer.
The commands in the brief name the board and run the build that wrote it.

An agent that stops without a report still lands in Review, so that nothing waits
unseen, but the item is marked: `⚠ no report` on the card, and a note in the
details, the Done dialog, `item show`, the review brief and the notification. If
it only had a question, answer it; the agent can report from Review as well,
which removes the mark. When an item goes back to In Progress, its report stays
in the history only.

### Follow-ups

A Reviewer or a Developer Agent often finds something that is worth handling later but does
not stand in the way of accepting the item: a suggestion, or a limitation of the solution.
It records each one as a follow-up:

```bash
# With the Completion Report
herdr-scrum --board my-repo item move S-12 review --summary "Added a retry; tests pass" \
  --follow-up "Uploads above 1 GB are slow" --follow-up "The retries have no limit"
# With an approval, not with a rejection
herdr-scrum --board my-repo item review finish S-12 --verdict approved --token <token> \
  --follow-up "The flag --retry is not in the README"
```

The built-in briefs say when to do that. What the item has already is not recorded again,
even if you have dealt with it.

`item show`, the details in the TUI and the Sprint Review show them, with who left them and
what became of them. You decide about each one; nothing is created by itself:

- `O` in the TUI lists the open ones of the whole board, oldest first. `n` puts the selected
  one into the Product Backlog, `x` dismisses it, and `a` shows those too that you have dealt
  with.
- In the CLI, `follow-up list` shows them with their numbers (`--all`, `--item S-12`), and
  `follow-up file 3` and `follow-up dismiss 3` do the same as `n` and `x`.

The new item is a task with the label `follow-up`, whose description says where it is from.
Both items refer to each other, and a follow-up becomes an item only once. One that you
dismissed can still be filed. No work waits for a follow-up, so it does not count as your
turn, and you are not notified.

### Looking at the changes

`D` in the TUI shows what an item has changed, so that you can judge it before you
accept it. The board has no diff viewer of its own: it runs your command in a Herdr
pane over the board, in the item's worktree. The board is back when the command ends.

```toml
[ui]
diff_command = "git diff {base}...{branch}"   # default
```

| Placeholder | Value |
|---|---|
| `{base}` | the item's Base Branch |
| `{branch}` | the item's branch |
| `{worktree}` | the path of the item's worktree |
| `{key}` | the item's key, such as `S-12` |
| `{board}` | the board's slug, for `herdr-scrum --board` |

- The command runs with `sh`. Values are quoted where the shell needs it, so leave
  out quotes of your own.
- The default shows what accepting the item would merge, so uncommitted changes are
  not in it.
- Only items started in `worktree` mode have a branch to compare. After the worktree
  is removed, commands without `{worktree}` still work, in the main checkout. For a
  Done item, `D` runs the default instead of a command that needs the worktree.
- For a Done item that the finalizer merged, `{base}` and `{branch}` are the two
  commits that its merge joined, so the default shows what the merge brought in. The
  branch itself is gone by then. If `[finalize] merge_args` made it a fast-forward,
  there is no merge commit to go by, and `D` says so.
- The pane waits for Enter if the command fails or ends within two seconds, as a pager
  does when the diff fits on the screen.

To comment on lines and send the comments back as Rework, use
[`plannotator-tui`](https://github.com/plannotator/plannotator-tui):

```toml
[ui]
diff_command = '''
notes=$(mktemp) &&
PLANNOTATOR_TUI_DELIVER_CMD="sed '/^Treat the findings above/,\$d' >> $notes" \
  plannotator-tui review {worktree} --base {base} &&
if [ -s "$notes" ]; then
  herdr-scrum --board {board} item rework {key} --from-file - < "$notes"
fi
'''
```

Write your comments and send them with `E`. Once you quit with `q`, `item rework`
returns the item to its agent with all of them; without comments nothing happens.
`sed` drops the closing instructions that `plannotator-tui` adds, because they tell
the agent not to change any code yet. The pane has to find both programs on the
`PATH` of the Herdr server; [Install](#install) shows how to link `herdr-scrum`.

### Rework

`item rework KEY "reason"` returns an item from Review in one step: it moves the
item to In Progress, tells the Developer Agent why, and keeps the whole reason in
the item's history as a `rework_requested` event. `--from-file FILE` reads the
reason from a file, `-` from stdin.

- If the item's agent is still running, it gets the reason as a message.
- If it is gone, a new agent starts where the work is; in `worktree` mode that is
  the same worktree. Its brief lists every reason so far. `--agent` and
  `--agent-arg` choose the agent, as for `item start`.
- If it is Waiting for Approval, nothing happens: answer it first, then return
  the item again. A second agent would work on the same files.

[Automatic Review](#automatic-review) returns items in the same way, as an
`auto_rework_requested` event. If the reason is a [failed merge](#unmerged), the event
and the message to the agent say so.

The item also stays in Review while a review or finalize is pending (unless
[Automatic Review](#automatic-review) stopped without a verdict or the
[finalizer](#finalizer-stopped) without a result), and when the reason
cannot be delivered or the new agent does not start. An open dependency
stops a Rework like it stops a start; in the CLI, `--force` skips that check.

In the TUI, `w` on a Review item opens a form with a draft of the reason: what the
Reviewer said, with the unmet Definition of Done entries, which checks failed, or why
the merge failed, whichever came last. Type to add to it or press Enter to edit it in `$EDITOR`, then
press Tab and Enter to send it. If sending fails, the next `w` brings your text
back. Moving the item to In Progress with `m` still only changes the status.

### Definition of Done

The Definition of Done (DoD) is the quality bar every Done item must meet. It
is briefed to the implementing agent, judged entry by entry by the reviewer,
and checked by the Review → Done gate:

```toml
[dod]
items = [
  { text = "Unit tests pass", check = "cargo test" },
  { text = "No clippy warnings", check = "cargo clippy -- -D warnings" },
  { text = "CHANGELOG updated" },
]
enforce = "warn"     # off | warn (default) | block
# timeout_secs = 600 # per check

# A board can replace the global DoD:
[boards.my-repo.dod]
items = [{ text = "Docs build", check = "mdbook build" }]
enforce = "block"
```

- The built-in task briefs (en/zh) include the checklist through the
  `{definition_of_done}` placeholder; a custom `[start]` template that omits
  it still gets the checklist appended.
- The reviewer brief asks for one verdict per entry with
  `item review finish ... --dod-json '[{"text":"Unit tests pass","met":true}]'`
  (entries are matched by `text` or 1-based `index`). With `enforce` other
  than `off`, an approval must cover every entry and may not approve an unmet
  one (`block` rejects such a verdict, `warn` records it with a warning).
  Entries whose checks [have passed](#passed-checks) may be left out.
- Accepting Review → Done (CLI `item move`, bulk moves, the TUI `d` dialog,
  and `review.auto_done`) runs every entry that has a `check` in the item's
  checkout (its worktree in `worktree` mode, otherwise the board repository).
  Failed checks and entries the reviewer marked unmet are failures: `warn`
  prints them and still moves the item, `block` refuses the move.
  In the CLI, `--force` skips the gate and records a `dod_bypassed` event. Each run is
  stored as a `dod_checked` event with the commit it ran on.
- Checks find the programs that your shell finds, also from a board in Herdr; see
  [which `PATH` they use](#path-of-setup-and-checks).
- A check that has passed on the commit in the checkout is not run on it again.
  That needs a checkout without uncommitted changes, untracked files included;
  a changed command counts as another check.
- <a id="passed-checks"></a>In `worktree` mode the reviewer and the finalizer do not
  repeat them either, once every check has passed on the item's commit. The review brief
  lists the results and asks the reviewer to read the code, run the tests that belong to
  the acceptance criteria and try the change out instead. Entries that the reviewer does
  not report are filled in from the results; in `--json` they have a `checked_commit`. If
  it reports one as unmet, that counts. The finalizer still tests if the merge brings in
  new commits.
- `item show` (and `--json` → `"dod"`) and the TUI details panel / Done dialog
  show each entry as `[x]` met, `[!]` failing or `[ ]` unverified. `item show` and
  the details also show the command of a failed check and the end of its output.
- `doctor` reports empty or duplicate entries and `block` without any check.

The TUI refuses batch Done while DoD checks are enabled, so checks always run
in the background for one item at a time.

#### Automatic Review

With `auto = true` under `[review]`, or under `[boards.<slug>.review]` for one
board, an item takes care of itself between its report and your acceptance. Moving
it to Review, by its agent's [Completion Report](#completion-report) or by you,
starts this:

1. The checks of the Definition of Done run in a Herdr tab next to the item's work,
   where you can watch them. Without any, or with `enforce = "off"`, this step is
   skipped.
2. A Reviewer (`[review] agent`) judges the item, as after `item review start`. If a
   check failed, `enforce = "warn"` leaves it to the Reviewer, whose brief has the
   results; with `block` the item goes straight back.
3. If the Reviewer approves, the item waits in Review for you, with what is worth
   handling later as [follow-ups](#follow-ups). If it rejects, the item goes back for
   [Rework](#rework) with the Reviewer's note, and starts over with the next report. With `auto_done` on, an
   approved item is [accepted without you](#automatic-acceptance) instead.

It stops and leaves the item in Review when it needs you. The card then says `⚠ needs
you`, `item show` and the top of the details say why, and with
`notifications.enabled` you are [told once](#notifications):

- The item was not accepted, or [could not be merged](#unmerged) without a change to it,
  and has already been returned `max_rework` times in a row (default 2; 0 never returns
  one). When you return it yourself with `item rework`, the count starts again.
- The agent reported again without a new commit since the Rework. The same work is not
  judged twice. Outside of `worktree` mode agents are not told to commit, so there
  uncommitted changes count as new work.
- The Reviewer exited or stopped without a verdict. No other one is started, and it
  does not count as a Rework. If it only had a question, answer it: its verdict still
  counts. Or go on without it: return the item, accept it or ask for another review.
  That cancels the old review, and a verdict that comes later changes nothing.
- The checks were interrupted, no Reviewer could be started, or the item could not be
  returned, for example because its agent is Waiting for Approval.
- The Reviewer [has a question at its start](#when-an-agent-asks-something-at-its-start).
  The card then says so instead: `⚠ codex waits for you in demo: f, then v`.

Good to know:

- An item whose agent only stopped, without a report, is left alone: the agent may just
  have a question.
- The sandbox of an agent or a Reviewer may keep it from reaching Herdr. The next sync,
  which the event hook, the TUI and `sync` all do, then takes the next step.
- A tab closes once it is done. One with failed checks, or in which something else went
  wrong, stays open until the item leaves Review or is reported again.
- An item whose checks are running cannot be accepted, except with `--force` in the CLI.
  If their tab is closed before the end, the card says `checks interrupted`.
- After an `item review start` of your own, a rejection waits for you.
- With `auto_done` on as well, an approved item does not wait for you either, see
  [Automatic Acceptance](#automatic-acceptance).

`item check S-1` runs the checks in your own terminal, also with `auto` off, and
exits with an error if one fails. Nothing follows from the result, unless Automatic
Review was still waiting for the checks: then it goes on with yours.

#### Automatic Acceptance

With `auto_done = true` under `[review]`, an item that a Reviewer approves is accepted
as if you had pressed `d`: the Definition of Done is checked, and with `[finalize]
agent` the finalizer tests and merges it. Together with `auto = true`, nobody has to do
anything between an agent's report and Done:

```toml
[review]
auto = true
auto_done = true

[finalize]
agent = "claude"

[boards.my-repo.review]     # this board keeps the acceptance to you
auto_done = false
```

This means that work gets into the Base Branch before you have looked at it; [ADR
0003](docs/adr/0003-an-approval-can-accept-and-merge.md) has the reasons and the price.
Pushing is still up to you, and so is starting the next item. `doctor` shows for which
boards it is on.

- Only what was reviewed is accepted. With a new commit since the review, or uncommitted
  changes in the checkout, the item waits for you, and the finalizer may add nothing but
  merges with the Base Branch. New files count as changes, whatever
  `status.showUntrackedFiles` says. In `shared` and `per-item` mode items share a
  checkout, so changes that belong to another item count too; `worktree` mode avoids
  that. While the repository has no commit at all, every item waits for you.
- An item that depends on unfinished ones (`item depend`) waits for you as well. `d`
  does not check that; it is up to you whether to accept the item before them.
- <a id="unmerged"></a>If the item cannot be merged without a change to its code, it goes
  back to its agent for [Rework](#rework), with the finalizer's note as the reason. That
  is so when the tests fail on it together with the Base Branch, or when it is not obvious
  how to resolve a conflict. The agent first merges the Base Branch into the item's branch
  and then solves the problem. After its report the item is checked, reviewed, accepted
  and merged as before. This needs `auto = true` and counts towards `max_rework`, together
  with the rejections.
- If the item cannot be accepted, its merge fails for another reason, such as a missing
  permission, or the finalizer [stops without a result](#finalizer-stopped), it stays in
  Review and you are [told once](#notifications) why. Nothing is tried again; go on with
  `d`, `w` or another review.
- You come first. Until it is accepted you can accept or return the item yourself, or
  keep it in Review with `item review cancel`. Once the finalizer has started, that
  command refuses, and `item finalize cancel` stops the merge. After a failed merge you
  can do the same until the item is back with its agent. With `auto` on, a new report
  starts another review.
- What was approved before you turned `auto_done` on still waits for you.
- With `auto` off it applies to the reviews that you start with `v` or `item review
  start`.
- It runs in a Herdr tab, as the other steps do. If the Reviewer's sandbox cannot reach
  Herdr, the next sync opens the tab.
- The history (`auto_accepted`), `item show` and the details say that an item was
  accepted automatically, and which commit had been approved.

### Sprint timebox, scope and flow

- **Cancel**: `sprint cancel --reason "..."` ends the active sprint early when
  its goal became obsolete. Unfinished work returns to the backlog (with a
  `sprint_cancelled` event), Done work stays with the sprint, and the sprint
  records no velocity, so forecasts and `report velocity` ignore it.
- **Scope changes**: joining or leaving a sprint is logged as
  `added_to_sprint` / `removed_from_sprint` events. Closing a sprint freezes
  the points added or removed after its first day (`scope_added_points`,
  `scope_removed_points`); `sprint close` prints them and `report velocity`
  shows a *Scope change* column next to *Committed* (the final scope).
  Burndowns gain a scope column and a burnup chart (`report burndown`; the TUI
  `B` chart adds a scope line), so added work is not mistaken for slow work.
- **Timebox**: an active sprint past its end date is flagged in the TUI header
  (`overdue Nd · X to close`) and by `sync` (`sync --watch` repeats it
  hourly; the background timer writes it to its log). The
  [Facilitator](#facilitator) notifies you of it once a day. With

  ```toml
  [sprint]
  auto_close = true      # close overdue sprints from sync / the TUI
  # forecast_sprints = 3 # closed sprints averaged for forecasts
  ```

  the overdue sprint is closed automatically instead.
- **Forecast**: `sprint start` prints the average velocity of the last closed
  sprints and suggests it as capacity (`--json` → `forecast`), and the sprint
  planner is told to size the plan to it.
- **WIP aging**: `report aging [--hours 48] [--stale]` lists In Progress,
  Blocked and Review items by how long they have sat in their status.
- **Impediments**: `report impediments [--sprint NAME]` pairs every block with
  its unblock: reason, who raised it (human/agent), duration and resolution.
  `standup` shows each open block's reason and age, and `retro write` adds an
  *Impediments* section for the sprint.

### Facilitator

The Facilitator carries out Scrum Master facilitation in the background, so a
stuck agent, the day's progress and a due Scrum event are not missed
when nobody is watching the board. It only notifies the human and records its
own events, and does not message agents so far. It never changes an item's
status, order, points or Sprint scope
([ADR 0001](docs/adr/0001-facilitator-never-decides.md); terms in
[`GLOSSARY.md`](GLOSSARY.md)). It is off by default:

```toml
[facilitator]
enabled = true
standup_at = "09:00"         # local time; "off" disables the digest
approval_after_mins = 10     # Waiting for Approval -> Escalation
impediment_after_hours = 4   # Impediment -> Escalation

# Any setting can be overridden per board; unset fields are inherited.
[boards.my-repo.facilitator]
standup_at = "off"
```

It is a step of every sync, so something has to sync regularly:
`herdr-scrum watch install` sets up the [background timer](#background-timer) for
that. `sync --watch` does it too while it runs, and a single `sync` runs the
Facilitator once. They can run at the same time without repeating a reminder.
`doctor` warns if the Facilitator is on for a board and neither the timer nor a
`sync --watch` runs it.

It sends its [notifications](#notifications) whether or not `[notifications]
enabled` is set.

- **Escalations**: an agent that has been Waiting for Approval for 10 minutes is
  escalated once per wait (the clock restarts when the agent resumes). That can
  be the Developer Agent, whose item is Blocked meanwhile, or a Reviewer or
  Finalizer, whose item stays in Review. An Impediment (`item block --reason`) is
  escalated after 4 hours, then at most once a day. Each one is an `escalated`
  item event, counted by `report impediments` and `retro write`.
- **Daily standup**: after `standup_at` a one-notification digest around the
  Sprint Goal (goal items done, open goal items, in progress / review /
  blocked counts). A poll that missed the time (the machine slept) sends it
  later the same day; at most once a day, never without an active sprint.
  Nothing is written to disk; `herdr-scrum standup` shows the full report.
- **Sprint events**: the day before the active sprint's last day (or on it,
  if that day was missed). Once that day has passed, once a day until you close
  or cancel the sprint; with `[sprint] auto_close = true` a sync closes it, so
  there is no reminder. From the day after a sprint closes, once a day
  until its Sprint Review (`sprint review`) and Retrospective (`retro write`)
  are held; a cancelled sprint only needs the Retro. These reminders stop when
  the next sprint starts and never block starting it. Without an active sprint
  the board is reminded once a day. Reminders that need no active sprint only
  go to boards with item activity in the last 7 days.

Writing the document of a Sprint Review or Retrospective, in the CLI or the TUI,
records on the sprint that it was held (`review_held_at`, `retro_held_at`).
Printing or drafting one does not, and neither does finding a document there
already, unless you choose in the TUI to keep that. Which reminders were already
sent is kept in a separate table that is not backed up. `doctor` validates
`[facilitator]`.

### Notifications

A desktop notification means that an item cannot go on without you. What agents or
Automatic Review deal with, such as a report that is reviewed next, is not announced,
and neither is what you do yourself. The header of the board [counts the items that wait
for you](#your-turn) in any case. Two settings decide what you are told:

| You are told that | by |
|---|---|
| An item was approved and waits for you to accept it, unless `auto_done` accepts it | `[notifications] enabled` |
| An agent reported completion, unless Automatic Review takes it from there | `[notifications] enabled` |
| An agent stopped without a report, or ran `item block` | `[notifications] enabled` |
| Automatic Review stopped, for example because no Rework is left | `[notifications] enabled` |
| A review that you started ended with a rejection or without a verdict | `[notifications] enabled` |
| The merge of an accepted item failed, unless the item [goes back to its agent](#unmerged) for it, or [Automatic Acceptance](#automatic-acceptance) could not accept an approved one | `[notifications] enabled` |
| A Finalizer [stopped without a result](#finalizer-stopped) | `[notifications] enabled` |
| An agent, Reviewer or Finalizer has been Waiting for Approval for too long | `[facilitator] enabled` |
| An Impediment lasts, a Scrum event or the daily standup is due, or the sprint is overdue | `[facilitator] enabled` |

- Both are off by default. `[facilitator]` can differ per board; it needs
  [something that syncs regularly](#facilitator).
- On a board without the Facilitator, `[notifications] enabled` tells you at once that
  a Developer Agent is Waiting for Approval. Nobody tells you about a Reviewer or
  Finalizer then.
- You are told once, whether the event hook, the background timer, a TUI or a `sync`
  notices it first, and in whichever Herdr session. If the sandbox of an agent keeps
  its command from notifying you, the next sync does.
- `sync --notify` does what `[notifications] enabled = true` does, for that one `sync`.
- What happened more than a day ago is not announced any more.
- A notification is titled `herdr-scrum · <board>`. It is sent by `[notifications]
  command`, or else by `osascript` on macOS and `notify-send` on Linux. If that fails,
  you see a warning, and everything else goes on.

### Background timer

```bash
herdr-scrum watch install
```

This has launchd (macOS) or a systemd user timer (Linux) run a short process every
minute, from now on and after every login. It syncs all boards like
`sync --all-boards`, with automatic backups, and runs the Facilitator on the boards
that have it on. It reads the configuration each time, so changes apply at once.

- You install it once. Plugin updates move it to the new version.
- `watch status` shows whether it works, when it last ran and where its output is:
  in a log file on macOS, in the journal on Linux. If it does not work, `watch
  status` and `doctor` say why.
- While Herdr is not running, it does nothing. A standup digest that became due in
  the meantime follows later the same day.
- It asks one Herdr session, the one you install it from, or the default session if
  you do so outside Herdr without `HERDR_SESSION`. The Facilitator looks at the items
  of all sessions.
- It finds `herdr`, `git` and your notifier with the `PATH` of the shell that you
  install it from. If one of them moves elsewhere, run `watch install` again.
- On Linux, user timers only run while you are logged in, unless you enable
  lingering with `loginctl enable-linger`.

### Product Goal

Each board can carry one active Product Goal, the long-term objective the
backlog is ordered toward:

```bash
herdr-scrum boards goal set "The fastest way to review agent work"
herdr-scrum boards goal show            # active goal + history (--json)
herdr-scrum boards goal achieve --note "v1 shipped"   # or: abandon
```

A new goal can only be set after the active one is achieved or abandoned;
closed goals stay as history (and in backups). The TUI header shows the
active goal (`◆`) if there is room, the sprint planner is asked to serve it, and `sprint
review` prints it.

### Definition of Ready and refinement

```toml
[dor]
require_acceptance = true
require_points = true
# require_description = true
# require_dependencies_done = true   # every dependency Done/Cancelled
# max_points = 8                     # larger items must be split
enforce = "warn"                     # off | warn (default) | block
```

Rules are off until configured (and `[boards.<slug>.dor]` overrides them per
board). Backlog/Ready items that miss a rule show `⚠ not ready` on their TUI
card and the missing rules in the details panel, `item show` reports them
(`--json` → `"dor"`), and `item list --not-ready` lists them. Moving Backlog →
Ready warns (`warn`) or is refused (`block`); in the CLI, `--force` bypasses and records
a `dor_bypassed` event.

`item refine KEY` asks the sprint planner's headless backend (read-only) to
complete the acceptance criteria, estimate the points and, when the item is
too large, propose a split. It shows the proposal and asks before writing
(`--apply` writes without asking; `--json` prints it for review). Accepted
acceptance criteria and points replace the item's, a suggested description
only fills a missing one, and split items are created in the backlog as
children of the refined item. `--from FILE` applies a hand-written refinement
JSON without calling the planner.

`item estimate KEY [--runs 3]` asks several independent planner sessions for
a Fibonacci estimate and shows each answer, the range and the median, and
flags estimates that diverge by more than one step. It never writes the
points; you pick the number with `item edit KEY --points N`.

### Sprint Goal

Mark the items that directly deliver the Sprint Goal with `item new
--goal-item` or `item edit KEY --goal-item` / `--no-goal-item` (the planner's
JSON plan accepts the same `goal_item` field). Goal items carry `◎` on cards.

- `standup` opens with a *Sprint Goal progress* section: goal items done out
  of the total and the unfinished goal items, blockers first.
- `sprint close --goal-met yes|partial|no [--goal-note "..."]` records the
  outcome. The TUI `X` dialog pre-fills it from goal-item progress and `g`
  cycles it. Goal-item progress is frozen on the sprint at close, before
  unfinished items return to the backlog.
- `report velocity` adds a *Goal* column and a goal hit rate; `retro write`
  includes the goal outcome and goal-item progress.

Any item can be a parent for another (no extra `kind` is introduced).
`item new --parent KEY` and `item edit --parent KEY` / `--clear-parent` set or
clear the link; self-parenting and cycles are rejected. `item show --json`
returns `"hierarchy": {"parent": "...", "children": [...]}`, and the TUI
details panel lists `parent` / `children` for the selected item. Archiving a
parent does not archive its children.

`item archive` soft-archives an item: it stays in the database and its events
remain, but it is hidden from lists, the board, standup and exports. Archiving
also releases any managed Herdr tab/badges and clears the link, so an agent
does not keep running unnoticed. Archiving an in-flight item (Ready, In
Progress, Blocked or Review) prints a warning, because it leaves sprint
accounting. `item unarchive` makes it visible again.
Archived items are still returned by `item show`, included in `backup`, and
excluded from `item list --ready`. Boards archive the same way: an archived
board is skipped by repository auto-resolution (use `--board <slug>` or
`boards unarchive` to reach it).

<a id="dependencies"></a>
`item depend` records a static blocker relationship between two items. Moving
an item to In Progress or starting it is refused while any blocker is not Done or
Cancelled; `--force` overrides the guard in the CLI. You can still accept such an
item; [Automatic Acceptance](#automatic-acceptance) leaves it to you. `item list
--ready` shows Ready items whose blockers are all finished. Self-dependencies,
duplicate edges and cycles are rejected. This is separate from the runtime `Blocked`
status: a dependency is a planning relationship, not an agent or human block. `item
show` reports `blocked_by` and `blocks`; the TUI marks blocked cards with `⛓`, lists both
directions in the details panel, and refuses the `m` move to In Progress while
a blocker is open.

In the TUI, `a` does the same for the selected item. It lists the other items of the
board with key, status and title: first what the item depends on already, then the
unfinished ones. Type to filter by key or title, choose with ↑/↓ and press `Space` to
add or remove the dependency; it is saved at once. A choice that would close a cycle is
refused, and the list names the item that already waits for this one. `Ctrl-U` clears the
filter, Enter or `Esc` closes the list.

`item transfer` copies or moves an item to another board. The new item starts
in the target board's product backlog and keeps kind, title, description,
acceptance, priority, points, labels, external ref, due date, estimate and
time spent. Links, events, dependencies, hierarchy and sprint membership are
**not** copied. `--copy` leaves the source visible; without it the source is
archived (its history stays) and records a `moved_to_board` event. The target
board must exist and must not be archived.

`--due` accepts `YYYY-MM-DD` and is rejected when it does not parse.
`--estimate` / `--spent` are minutes; clear them with `--clear-due`,
`--clear-estimate`, `--clear-spent`. `item show` prints all three. Overdue
items are marked on TUI cards (`due YYYY-MM-DD · overdue`, yellow) and in the
details panel; `item list --overdue` filters them on the CLI. Done and
Cancelled items are not shown as overdue.

`[ui] columns` sets the column subset and order; unknown or duplicate names
are ignored and an empty list restores the standard six. `[keys]` overrides
single-character actions. Action names: `new_item`, `edit`, `move`, `start`,
`review`, `rework`, `diff`, `prompt`, `done`, `block`, `unblock`, `rename`, `link`,
`unlink`, `focus`, `plan`, `archive`, `rank_up`, `rank_down`, `mark`, `filter`,
`clear_filter`, `reload`, `help`, `quit`, `sprint_start`, `sprint_edit`,
`sprint_close`, `sprint_history`, `sprint_review`, `retro`, `standup`, `planner`,
`toggle_cancelled`, `toggle_archived`, `toggle_details`, `burndown`, `cfd`,
`swimlane`, `your_turn`, `depend`, `follow_ups`, `boards`. A character already used by
another action is ignored; arrows, Enter, Esc, Ctrl-* and the detail scroll keys stay
fixed.

The board opens without the Details panel, so that the columns have the whole
height. `i` shows the panel for the selected item under the columns and hides it
again. With `[ui] details = true` the board opens with it. The key only affects the
board that is open, never the config file.

The footer shows the keys that help with the selected item, as `[keys]` binds
them: `D`, `w`, `v` and `d` in Review, `D`, `f` and `p` once an agent works on it,
`s` in Ready, and `y` while [items wait for you](#your-turn). In a narrow window the
most useful ones stay, and `?` and `q` are always there. `?` lists all keys as
`[keys]` binds them, in two columns from 116 columns on; `no key` stands for an action
that is bound to something no key sends, such as a tab. While you type a filter, or a
form or another overlay is open, the footer shows the keys for that instead, and the one
that ends or closes it is always there. The line above the columns
shows what an action came to, or why a key did nothing, until you press the next
key. What a background start or merge reports while a form or another overlay is
open appears once that is closed.

`[ui] theme` sets the colours of the TUI:

| Value | Colours |
|---|---|
| `"default"` | Tokyo Night, in a dark or a light variant to suit the background of your terminal |
| `"dark"` | always the dark variant |
| `"light"` | always the light variant |
| `"mono"` | only the colours that your terminal itself defines |

For `default`, the board asks the terminal for its background once, when it opens; in
a Herdr pane, Herdr passes on what your terminal said. If there is no answer within
about a tenth of a second, the board is dark. Set `"light"` if that happens in a light terminal, for
example over a slow connection. Reopen the board after you change the background or
this setting. Unknown names mean `default`.

`[ui] locale = "zh"` localizes the TUI: the header, the cards, the details with the
notes that the board itself writes into the history, the footer, the help, the forms,
every overlay (the standup, Sprint Review and Retrospective as well), the hints of the
planner, and all status messages of the board, also why it does not start, review, return
or accept an item. What you and the agents write stays as it is. The other detailed
errors and warnings that the messages quote from the store, the services, Git and Herdr
remain English, as in the CLI, whose output stays English so agents can parse it, like
the documents that are written to `docs/`. Unknown locales fall back to English.

Mouse capture is enabled by default: the wheel moves the selection (or scrolls
a modal), and a left click selects the card under the cursor. Set
`[ui] mouse = false` to restore terminal text selection. `Ctrl-Z` undoes the
last single-item move while its state has not changed (batch moves are not
undone); the item's history records that as a `move_undone` event. The board also asks
SQLite whether another process (for example the CLI) has written, and then reloads
within about 250 ms. What is written while it reloads is shown right after that.
`[ui] refresh_secs` still controls the periodic agent-state poll (1–300s).

<a id="marked-items"></a>
In the TUI, `Space` marks or unmarks the selected card (`✓`); the header shows
how many are marked, and the footer the keys for them. `m` with marks opens a batch move picker that only
offers transitions legal for **every** marked item; blocking is excluded there
(use `b` for a single item with a reason). `s` starts an agent on every marked
item, while `m` to In Progress only changes the status. `A` archives all marked items and
releases their managed tabs/badges; on an archived card it restores instead.
Archiving a card that already entered the flow (Ready, In Progress, Blocked or
Review) asks for confirmation, because it removes the item from sprint
accounting. `P` moves all marked items into the active sprint, or back to the backlog if
they are all in it already. Items that are Done, Cancelled, archived or already in the
sprint are skipped; the message says how many were moved, and how many were skipped and
why. As with `A`, items that already entered the flow only leave the sprint after a
confirmation. `Esc` clears the marks first, then the filter, one at a time, and only
quits when there is neither.

`item move --to STATUS --key KEY ...` moves several items in one SQLite
transaction; an illegal transition rolls the whole batch back. `item rank`
reorders inside the same status + priority group (`--top` or `--after KEY`),
and the TUI `[` / `]` keys do the same, except in Done, which the board sorts by
completion time. `item list` can filter by `--kind`,
`--label` (repeatable, all must match), `--priority`, `--text` (key, title,
description, acceptance, external ref, labels) and `--limit`.

Automatic backups are written by `sync` (including `--watch`) and when the TUI
starts, when `[backup] dir` is set and the interval has elapsed. Files are
named `board-<slug>-<YYYYMMDD-HHMMSS>.json`, use the same format as `backup`,
and the newest `keep` files are retained. The backup before a schema upgrade is a
different one: see [Going back to an older version](#going-back-to-an-older-version).

`sync` maps agent states onto linked items: `working → In Progress`,
`blocked → Blocked (by agent)`, and `done`/`idle → Review` (idle only counts
after a short grace period, so the initial idle state right after `start` is not
mistaken for the end of a run). Linked work whose agent or pane disappeared is
also returned to Review. Either way the item is marked as having no
[Completion Report](#completion-report). A human-set block is
never cleared automatically. **Done must be accepted from Review**, by you unless
[`[review] auto_done`](#automatic-acceptance) is on; the TUI `d` key opens a
confirmation dialog, which `j` / `k` scroll if it does not fit.

`item review start` adds an independent reviewer for a Review item. It runs in
its own pane (never the implementing agent), receives a read-only brief with
the acceptance criteria and a one-time token, and ends by calling `item review
finish` with `approved` or `rejected`. An approval marks the card `agent
approved` but leaves it in Review for the human, unless [`[review]
auto_done`](#automatic-acceptance) accepts it. A rejection leaves the note on the item
and also keeps it in Review;
return it with [`item rework`](#rework). [Automatic Review](#automatic-review) starts
Reviewers by itself and returns what they reject.

The brief says what is worth sending the item back for. The reviewer rejects it if

- an acceptance criterion or a Definition of Done entry is not met in situations that
  really occur,
- a defect causes wrong results, a crash, lost data or a security problem,
- the change broke existing behaviour,
- the evidence for this is missing, or
- in `worktree` mode, the implementation depends on uncommitted changes.

Everything else, such as a rare combination of circumstances, wording or style, does not
stop an approval. What of it is worth handling later the reviewer records as a
[follow-up](#follow-ups), and you decide whether it becomes an item of its own. `item show`
and the TUI details show it, and the whole note. A limitation that the agent admits in its [Completion
Report](#completion-report) is judged by the same bar. After a [Rework](#rework) the brief
lists why the item was returned since it was last accepted, by you or by Automatic Review.
The reviewer checks these reasons first, and rejects the item if one of yours is not
resolved.

The reviewer judges the acceptance criteria one by one. Each Markdown list item in
them (`- ...`, `1. ...`, nested ones too) is one criterion; without a list, the whole
text is one. The brief numbers them, and `--criteria-json` reports a verdict on each,
by that number (`index`) or by its `text`. An approval is refused, and nothing is
recorded, while a criterion is unmet or has no verdict. This does not depend on
`[dod] enforce`. `item show` (`criteria` in `--json`), the TUI details and the Done
dialog mark each criterion `[x]` met, `[!]` unmet or `[ ]` not judged, with the
reviewer's note. The suggested reason for a [Rework](#rework) lists the unmet ones. If
you edit a criterion after the review, it counts as not judged. Accepting the item is
still up to you, whatever the verdicts say.

The token is never printed by `--json` or `item review show`. A pending review
is cancelled when the item leaves Review or when the reviewer exits without a
verdict. A round belongs to one Review visit: leaving Review supersedes the
verdict, so an item that goes back through Ready/In Progress for rework does
not show the previous rejection again when it returns to Review. Earlier rounds
remain in `item review show` history. The TUI uses `v` on a Review card for the same start flow;
`[review] agent` chooses the kind pre-selected there (falling back to
`default_agent_kind`, then `claude`), and the dropdown can still change it per
review.

<a id="cancel-on-the-board"></a>
While a review goes on, `v` shows the Reviewer and for how long it has been at work;
while a merge goes on, `d` does the same for the finalizer. From there `f` goes to the
agent, and `c` cancels the review or merge once you have confirmed it with `y`, as
`item review cancel` and `item finalize cancel` do. The item stays in Review, where you
can have it reviewed again, accept it or return it right away; Automatic Review leaves
it to you. If the review or merge ends while the dialog is open, nothing is cancelled.

When `[finalize] agent` is set, accepting a Review item starts a finalizer
agent instead of moving it immediately. In the item's worktree, the agent merges
the item's Base Branch into its branch and runs the tests, then calls `item
finalize finish`. It does not test if the merge brings in nothing new and every
Definition of Done check [has passed](#passed-checks) on the item's commit: that is
exactly what gets merged. An item that an older version started has no recorded Base
Branch and gets the one a start would use now. The finish command merges the
tested work into the Base Branch with `merge_args` (default `--no-ff`), removes
the Git worktree, clears the item link, moves Review → Done, deletes the item's
local branch, and closes the implementation workspace/tab/agent last.

The Base Branch only moves in that command, after the tests:

- If they fail, or the worktree has uncommitted changes or untracked files, it stays
  where it is. The item stays in Review with a `finalize failed` event that says why,
  and its workspace stays open. An item that was accepted automatically [goes back to its
  agent](#unmerged) if its code has to change.
- If it got new commits since the agent merged it, for example from another
  accepted item, `finish` changes nothing and has the agent merge and test again.
- A checkout that is on the Base Branch, usually the main one, is
  fast-forwarded. If that would overwrite uncommitted or ignored files, nothing
  moves, they stay as they are and the finalize fails. Checkouts on other
  branches are not touched.

<a id="finalizer-stopped"></a>
A finalizer can also end its turn without a result, because it has a question or forgot
to record one. The card then says `⚠ needs you` instead of `finalizing`, the details and
`item show` say which finalizer it is, and with `notifications.enabled` you are [told
once](#notifications). It makes no difference whether you or
[`auto_done`](#automatic-acceptance) accepted the item. You can:

- answer it in its tab (`f` goes there). It goes on, the card says `finalizing` again, and
  its result counts as if it had not stopped. You are told again if it stops again.
- go on without it: accept the item again, return it or ask for another review. There is
  no need for `item finalize cancel`. That ends the old merge, and a result that comes
  later changes nothing.

A finalizer that has just got its brief is given 20 seconds to begin.

The item's branch is only deleted while it is exactly what was tested and merged,
whatever the main checkout is on. If it has a newer commit or is checked out in
another worktree, it stays and `finish` prints a warning; the item is Done all the
same. An item that gets to Done without a merge keeps its branch: with `--force`,
or on a board without a finalizer. When you reopen an item whose branch is gone,
its next start cuts a new one from the current Base Branch.

`merge_args` cannot influence how conflicts are resolved, because the agent does
that before, on the item's branch. `--squash` and `--no-commit` do not work: the
item's branch has to be merged for real.

`item move ... done --force` bypasses the gate, and bulk Done is rejected while
the gate is enabled. The TUI `d` confirmation runs the same background flow;
cards show `finalizing` / `finalize failed` / `⚠ needs you`. Agent briefs call
`herdr-scrum` by name if that leads to the running build, and by its full path
otherwise.

An agent's status reaches the board as soon as it changes, whether or not the
board is open: Herdr then runs the plugin's event hook. Agents that do not work
on any board cause no write. If an agent goes idle within the grace period, the
hook waits until it is over. Herdr reports no change when the pane of a working
agent is closed; the next sync or TUI refresh notices that.

An item that you hand back to its agent, with `item move KEY in-progress`,
`item unblock` or `item rework`, stays In Progress until the agent has worked on
it and stopped, even if it had stopped before. If the agent is Waiting for
Approval at that moment, the item becomes Blocked and the command says so.

What no agent triggers needs a regular sync: the Facilitator and automatic
backups. The [background timer](#background-timer) does that every minute.
`sync --watch` does it while it runs, on an interval of your choice (default 10s;
`--interval 5s`, `1m`, `1h`), and shows what happens: it reports every change that
agents caused since its previous poll, including those the hook or the TUI got to
first.

A sync only judges the agents of the Herdr session it runs in. Items whose agent
was started in another session stay as they are until something syncs there, and so
does their Automatic Review. The same goes for a Reviewer or Finalizer, which can run in
another session than the item's agent: it belongs to the session that you started it
from. The board shows the state of all of them.

Every session numbers its workspaces, tabs and panes from 1. What an item has in another
session is therefore left alone: when you finish, cancel, archive, unlink or transfer the
item, or close its sprint, its tab stays open and gets no badges, and a line such as
`the tab of S-1 stays open in the Herdr session work` says where to close it. When
Automatic Review accepts or returns such an item, the line is in its tab and, as a
`tab_left_open` event, in the item's history and details.
`item prompt` and `item focus` name the session and do nothing else. `item start` and
`item rework` begin with a new agent in this session, to which the item belongs from then
on; the old agent goes on until you stop it. In `shared` mode the board has a workspace
in each session.

What you start or link outside Herdr belongs to the session that the `herdr` command
uses there: the default one, or the one that `HERDR_SESSION` names.

With `notifications.enabled = true` you get a desktop notification when an item needs
you; see [Notifications](#notifications).

```toml
[wip_limits]
in_progress = 3
review = 5

[ui]
refresh_secs = 10   # 1..=300
mouse = true
theme = "default"   # follows the terminal; or "dark", "light", "mono"
locale = "en"       # or "zh"
columns = ["backlog", "ready", "in-progress", "blocked", "review", "done"]
details = false     # true: the board opens with the Details panel
diff_command = "git diff {base}...{branch}"   # see "Looking at the changes"

[keys]
your_turn = "y"
boards = "o"
follow_ups = "O"
new_item = "n"
move = "m"
start = "s"
done = "d"
filter = "/"
reload = "r"
help = "?"
quit = "q"

[backup]
dir = "/path/to/backups"   # omit to disable automatic backups
interval_hours = 24        # 1..=720
keep = 7                   # 1..=100

[notifications]
enabled = true
# Optional: invoked as `<command> <title> <body>`.
# Defaults to osascript on macOS and notify-send on Linux.
command = "my-notifier"
```

`item prompt` sends a message to the agent already linked to an item
and records a `prompted` event. `--from-file -` reads stdin. It fails when the
item has no linked agent or its agent is in another Herdr session, and it does
**not** retry `agent_blocked` or `agent_prompt_stalled`; inspect the pane before
resending. The TUI `p` key
opens a form for the message and sends it in the background. If it does not arrive,
the board says why, and `p` brings the text back until a message for that item has
arrived or you quit the board.

`item focus`, or `f` in the TUI, jumps to where an item is being worked on: to
the Finalizer while a merge is under way, to the Reviewer during a review, and
otherwise to the Developer Agent. An agent that
[has a question at its start](#when-an-agent-asks-something-at-its-start) comes
before all of them. If the agent is not running, it goes to the tab the agent was
in, then to its workspace. If the workspace is closed as well but the item's
worktree still exists, the worktree is opened again. When there is nowhere to go,
the message says why: the item has not been started, for example, its worktree
was removed after the merge, or it is worked on in another Herdr session.

`item prompt --capture` (optionally `--capture 80`) also records the agent's
recent output after delivery (default 40 lines) as an `agent_output` event,
capped at 2 KB. `sync --capture` does the same for every item whose status
changed. Capture failures are warnings; the prompt or sync still succeeds.
Both event kinds appear in the TUI details overlay and `item show --json`.

`report snapshot` records today's remaining/done points for the active sprint.
Snapshots also happen automatically (best effort) on `sync`, TUI reloads and
`sprint close`; repeated writes on the same day update that day's row. `report
burndown` defaults to the active sprint (then the most recently closed one),
supports `--sprint NAME` and renders a Markdown table plus ASCII bars whose `|`
marks the ideal burndown position, or JSON with `--format json`. `--out` writes
to a file.

`B` opens the same burndown as a chart in the TUI; Esc or `q` closes it. It has
three lines, and the legend beside the chart, or above it in a narrow window,
shows their values on the day of the latest snapshot:

- `●` and a solid line: the remaining points.
- `◇` and a dashed line: the scope, which is the remaining and the done points
  together.
- a dotted line: the ideal, from the capacity on the first day to 0 on the last
  day of the sprint.

Each `●` and `◇` is a snapshot, at its real date, so a day without a mark has no
snapshot. The first and the last date under the chart are the start and the end
of the sprint, and a vertical line marks today. An overdue sprint goes on to the
right of its end.

`report cfd` rebuilds the per-day status counts of a sprint from the item event
log and renders a Markdown table plus stacked bars (`B` backlog, `R` ready,
`I` in progress, `X` blocked, `V` review, `D` done), or JSON with `--format
json`. It counts items currently in that sprint and not archived. For a closed
sprint whose items have since moved away, the rebuild undercounts.

`F` opens the same cumulative flow diagram in the TUI. Each day is a column in
which the statuses are stacked, from Done at the bottom to Backlog at the top, so
its height is the total of that day. The legend to the right of the chart shows
the colour and the pattern of each status, with the counts of the latest day.
Every status with items gets at least one row if there is room, so with more
items than rows the heights are approximate.

`W` opens a swimlane overlay in the TUI: rows are lanes and columns are the six
statuses, with each cell listing the item keys in that status. Keys that do not
fit are counted instead: `S-20 S-21 +3` stands for five items, and a narrow cell
shows only the number, such as `+5`. Done begins with what was completed last, as on
the board. Lanes are grouped by item kind by default; `g` cycles kind, label and
agent. Grouping by label lists an item in each of its label lanes. The overlay
reads the items currently shown on the board (respecting the view and filter),
skips archived and cancelled items, and closes with Esc or `q`.

When a sprint closes while the TUI is open, the board asks whether to hold its
Sprint Review now, and once that is written, whether to go on with the
Retrospective. You can skip either. `I` and `T` open them at any time, for the sprint you are viewing
(`V`) or else for the active or last closed one.

`retro write` writes the Retrospective to `docs/retro/<sprint-name>.md` (or
`--out`). It starts with what the board recorded: dates, goal, capacity, committed
points, velocity, remaining points at close, completed and returned items, every
Rework and Impediment with its reason, and the time in each stage. The sections
"What went well / What to improve / Action items" are for your notes. An existing
file is not overwritten unless `--force`; `--edit` opens it in `$VISUAL` /
`$EDITOR` when running in a terminal.

With `--draft` the planner backend (`[sprint_planner]`) drafts these notes from
the board's records. It opens them in your editor and writes the document only
after you confirm. Actions you mark with `[x]` go into the Product Backlog; the
others are only listed in the document. If you decide against it, or the document
cannot be written, your notes are kept, and the next `retro write --draft` goes on
from them instead of asking the planner again. Without a terminal, or with
`--json`, the draft is only printed. `--from FILE` (`-` for stdin) writes notes in
that format.

`T` in the TUI does the same: `d` drafts in the background, `e` opens the notes in
your editor, `Tab` and `Space` select actions, and `w` writes. A draft has to go
through the editor before `w` writes it. If the document exists already, you
choose whether to overwrite or keep it. Notes you have not written yet come back
with `T` until you quit the board.

Retrospective action items are tracked work, not checkboxes in a document.
`retro add-action [--sprint NAME] "..."` creates an `improvement` item in the
Product Backlog (priority 2 by default, `external_ref = retro:<sprint>`);
`retro actions` lists the open ones (`--all` includes finished ones).
`retro write` lists open actions from earlier retrospectives first and the
sprint's own actions under *Action items*. The sprint planner sees open
improvements and recommends pulling at least one into the next sprint.
`improvement` is also a regular kind for `item new --kind`.

`sprint review [--sprint NAME]` collects the sprint's Increment into
`docs/review/<sprint>.md` (`--out PATH`, or `--print` for stdout; an existing
document is kept unless `--force`). Only Done items that meet the Definition
of Done are part of the Increment; Done items whose DoD failed, or that were
forced past the gate, are listed separately under *Not in the Increment*.
Each entry shows the merged branch and the base-branch commit recorded by the
finalize gate. `--feedback "..."` (repeatable) turns each piece of stakeholder
feedback into a Product Backlog story (`external_ref = review:<sprint>`,
label `feedback`). *Follow-ups* lists what agents left for later on the items of the
sprint and you have not [decided about](#follow-ups). The TUI `I` key opens the same review; `a` adds feedback
and `w` writes the document, asking first if there is one already. With

```toml
[sprint_review]
tag = true             # tag the base branch when a sprint closes
# tag_prefix = "sprint/"
```

closing a sprint tags the base branch (`[worktree] base_branch`, else the
current branch) as `sprint/<name>`, anchoring the Increment.

`sprint start`, `sprint schedule` and `sprint edit` accept `--capacity N`
(story points); `sprint edit --clear-capacity` removes it. Capacity is shown
by `sprint current` but does not block anything. WIP limits are configured in
`[wip_limits]`; exceeding them prints a warning on `item move` and in the TUI
status line, but never blocks the move. Archived items do not count.

`report velocity` lists the most recent closed sprints with committed points
(sum at close, excluding Cancelled), done points (velocity), completion
percentage and the average. Sprints closed before this feature show `-` for
committed. `report cycle` lists Done items with lead time (`created_at` →
completion) and cycle time (first In Progress → completion), plus average and
median, as Markdown or JSON.

`standup` reports yesterday (items that reached Review/Done in the window),
today (In Progress), and blockers. `--out` writes the Markdown report to a file.

In the TUI, `t` opens the same report as a scrollable overlay over the whole
board (not just the sprint currently in view). `↑`/`↓`, `j`/`k` and PageUp/
PageDown scroll; `r` rebuilds the snapshot from the latest board state and
`w` writes `standup-YYYY-MM-DD.md` next to the repository root (or in the
working directory when the board has no repo). Esc or `t` closes it.

`sync` and `badges` publish `scrum_key`, `scrum_status`, `scrum_agent`,
`scrum_points` and `scrum_sprint` tokens on each linked tab's pane. In shared
mode the workspace itself carries a summary instead: `scrum_items`,
`scrum_working`, `scrum_blocked` and `scrum_review`. In per-item and worktree
modes the item tokens stay on its dedicated workspace. Herdr rejects dotted token keys,
so the names use underscores. Add the custom tokens to your sidebar config,
for example `rows = [["state_icon", "workspace", "tab"], ["agent", "$scrum_status"]]`.
The `startup` hook reapplies badges to every board after a server restart.

`item edit` without flags opens `$VISUAL` / `$EDITOR` / `vi` on a simple
template. The TUI `e` key does the same with terminal suspend/resume. `/`
filters by key, title, description, acceptance, external ref, agent or label;
Enter or `Esc` ends the input and keeps the filter. After that, `Esc` or `c`
clears it, and the selected item stays selected. If no item in the view matches, the board
says so, with the key that clears the filter.

What you write in the editor is not lost if it cannot be saved: a field is wrong, the
title is empty, the database refuses it or the editor exits with an error. The message
names the field and the file, which is in `unsaved/` in the state directory. Edit the
item again, with `item edit KEY` or `e`, and you go on from there, with the reason above
your text. The full details of the item (`Enter`) show the reason and the file until
then. To discard the text, empty the file. Once it is saved, the file is removed. In the
forms of the board, your text stays in the form if the editor fails. An empty `$VISUAL`
or `$EDITOR` counts as not set.

The TUI `n` key opens a full new-item form: Title, Kind, Priority, Sprint,
Points, Labels, Description, Acceptance and a Create button. Tab / Shift-Tab
moves between fields.

Kind / Priority / Sprint are dropdowns: Enter or Space opens the list, ↑/↓
selects and Enter confirms (←/→ also cycles quickly). Description and
Acceptance open `$EDITOR` for multi-line text, with a preview shown in the
form. Enter on Create submits and Esc cancels. New items follow the Sprint
field: `auto` joins the active sprint, `current` requires one, and `backlog`
keeps the item unassigned.

<a id="esc-in-a-form"></a>
`Esc` closes a form right away only if you have not changed anything in it.
Otherwise the first `Esc` keeps the form and says
`Press again to discard what you entered`; a second one closes it, and any other key
goes on with the form. This holds for every form with a text input, the feedback in the
Sprint Review and the message in the sprint planner. A form that opens with values, such
as the length of a sprint or the name of the board, only asks if they differ from those.
While there is something to lose, the footer shows `Esc Esc Discard`.

Pasted text goes into the current input as a whole: it never submits a form or
triggers a shortcut, and without an input nothing happens. Messages to an agent,
block reasons and notes, rework reasons, the description, the acceptance criteria
and the planner keep the line breaks. Inputs of one line, such as the title, the
labels and the filter, turn them into blanks, and number fields only take the
digits.

The modal uses a ratatui `Table` for field alignment, a `List` for each
dropdown, rounded `Block` borders and a centered `Create` button.

TUI item actions mirror the CLI:

| CLI | TUI |
|---|---|
| `item new` | `n` |
| `item edit` | `e` |
| `item move` | `m` (only legal transitions are listed) |
| `item move --to` (batch) | Space marks items, then `m` moves them together |
| `item archive` (batch) | `A` archives all marked items |
| `item unarchive` | `H` shows the Archived column, `A` restores marked archived items |
| `item depend` / `item undepend` | `a` (list of items; type to filter, `Space` adds or removes) |
| — | `P` (into the active sprint or back to the backlog, also for all marked items) |
| `item rank` | `[` / `]` (within the same priority group; not in Done) |
| undo the last move | `Ctrl-Z` (single-item moves) |
| `item start` | `s` (agent kind dropdown + dry-run toggle; dry-run shows the prompt) |
| `item start` (several keys) | Space marks items, then `s` starts them together |
| `item review start` | `v` on a Review item (same agent/dry-run form); Automatic Review starts it too |
| `item review cancel` | `v` while the review goes on, then `c` |
| — | `D` (the item's changes; see [Looking at the changes](#looking-at-the-changes)) |
| `item check` | — (Automatic Review runs the checks, and so does accepting with `d`) |
| `item rework` | `w` on a Review item (form with the Reviewer's opinion, the failed checks or the merge failure) |
| Review → Done | `d` (confirmation; merge/cleanup runs when `[finalize]` is set) |
| `item finalize cancel` | `d` while the merge goes on, then `c` |
| `item prompt` | `p` (send a message to the linked agent) |
| `item focus` | `f` (jump to the agent working on the item, or to its tab, workspace or worktree) |
| `item link` | `L` |
| `item unlink` | `U` (confirmation) |
| `item block` / `item unblock` | `b` / `u` (reason/note prompt) |
| `item show` | Enter (read-only overlay) |
| — | `i` (shows or hides the Details panel under the columns) |
| `item list` | Board + `/` filter |
| `item list --status cancelled` | `C` toggles the Cancelled column |
| `item list --include-archived` | `H` toggles the Archived column |
| `standup` | `t` (scrollable overlay; `r` refresh, `w` write Markdown) |
| `sprint review` | `I` (`a` add feedback, `w` write the document) |
| `follow-up list` | `O` (`a` shows all or only the open ones) |
| `follow-up file` / `follow-up dismiss` | `O`, then `n` / `x` |
| `retro write` | `T` (`d` draft with the planner, `e` edit the notes, `w` write the document) |
| `report burndown` | `B` (chart for the active sprint, or the last closed one) |
| `report cfd` | `F` (cumulative flow for the active sprint, or the last closed one) |
| — | `W` (swimlanes grouped by kind/label/agent; `g` cycles the grouping) |

Both have the same rules for a move, a start, a Rework and an acceptance. If one of them
is in the way, the TUI says what you can do about it on the board. There is no `--force`
in the TUI; use the CLI for that.

Start, review, Rework and finalize runs and messages to an agent happen on background
workers. After you confirm, the card immediately shows `starting…`, `reviewing…`,
`returning…`, `finalizing…` or `messaging…`, before herdr has created the tab, booted the
agent or delivered the message; a second such action for the same item is rejected while
it runs. Quitting the board does not wait for them: a message that was being sent may
have arrived without being in the item's history. A finalizer prefers a tab
in the item's own dedicated workspace (per-item/worktree mode) and falls back
to the board's shared workspace when that workspace is shared or already closed.
A `worktree` item's workspace closes as soon as the item is Done, and a
finalizer in it closes too; what it reported stays in the item's event history.

Cancelled items are hidden by default so the board keeps its six-column
layout. Press `C` to append a dimmed Cancelled column; press it again to hide
the column. `Cancelled → Backlog` remains a legal move (`m`) to reopen an item.
While a sprint is active, the Current work has only what was cancelled in that
sprint; `V` → **All items** shows the rest.

Archived items work the same way: press `H` to append a dimmed Archived column
(newest archive first). Archived cards are frozen — workflow actions ask you to
restore them first — and `A` on a marked archived card unarchives it.

`export` renders the board as Markdown, JSON, CSV or HTML; `--out` writes a
file. `--include-events` adds the event history to JSON exports.

`import markdown` reads unchecked `- [ ]` / `* [ ]` bullets into backlog items.
`import github` uses `gh issue list` (install `gh` and run `gh auth login`);
open issues become tasks (labeled `bug` becomes a bug), keep their labels,
store `github:owner/repo#N` in `external_ref`, and skip issues already
imported by that ref. Issue bodies are treated as untrusted external text:
they are stored in the description with a warning header and truncated at
8000 characters. Both importers support `--dry-run`, `--json`,
`--sprint auto|current|backlog` and report imported keys, skipped refs and
truncated bodies.
`backup` writes the versioned JSON backup format, including every sprint, its item
events and the follow-ups; `--out` writes a file. `restore` inserts a backup into a
fresh board named by `--as-slug`; the slug must not already exist. `--repo-root`
overrides the saved repository path, and `--dry-run` validates and prints counts
without writing. Herdr workspace/pane/tab/agent links are **not** restored — run
`item start` again after restoring.

The Details panel (`i`) shows the last ten events and any event notes (block
reasons, unblock notes), with times in your local time zone. `J` / `K` (or PageDown /
PageUp) and Home / End scroll it when the content is taller than the panel; they do
nothing while it is hidden, and it always appears from the top. Press Enter on a card to open the same information as a
read-only popup with the full event history, timestamps and wrapped
description/acceptance text; `j`/`k`, PageUp/PageDown and Home/End scroll it,
`r` reloads the snapshot in place (keeping the scroll position), and Esc /
Enter closes it. Background refreshes leave the popup untouched so the text
does not shift while it is being read, except that an async review or finalize
round changing state refreshes it once in place (scroll position kept).
The panel and the popup keep the line breaks and the indentation of the
description, the Completion Report and the notes of the Reviewer and the
Finalizer, and align long lines when they wrap. So do the standup, the Sprint
Review, the Retrospective and the planner.

Moving through the `m` picker keeps the blocking semantics: choosing Blocked
opens the same reason prompt as `b` and records `blocked_by=human`; moving a
blocked item back to In Progress opens the same note prompt as `u`.

The state machine is strict: `Ready → In Progress → Review → Done`.

Run `herdr-scrum --help` for the full command list.

## Agent skill

`skills/herdr-scrum/` is a portable [Agent Skill][agent-skills] that teaches a
coding agent how to work the board through the CLI: read the active sprint,
file and claim items, report blockers, move finished work to Review, and build
a standup. It follows the same rules as the board — above all, **Done is a
human decision** unless the board opts into `review.auto_done`; an independent
reviewer records a verdict and never moves the item to Done itself.

Install it with the [`skills` CLI][skills-cli], which indexes public
repositories containing `skills/<name>/SKILL.md`, detects installed agents, and
links the skill into their directories:

```bash
npx skills add maybewaityou/herdr-scrum --skill herdr-scrum
```

`skills add` installs to the project by default; add `-g` for user-level
directories. It links rather than copies by default (`--copy` to copy). The
supported agents include Claude Code, Codex, pi, oh-my-pi (omp), and
Antigravity.

The skill ships a small `scripts/scrum.sh` wrapper that finds the
`herdr-scrum` binary through `HERDR_SCRUM_BIN`, `PATH`, the checkout's
`target/release/`, a Herdr plugin installation, or an optional
`.herdr-scrum-bin` file, so agents do not need the binary on `PATH`.

[agent-skills]: https://agentskills.io
[skills-cli]: https://skills.sh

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

## Security

A Herdr plugin is ordinary code that runs as your user and can call the full
Herdr CLI. Review the manifest and source before installing third-party plugins.

`cargo audit` reports no vulnerabilities or warnings. Date and time handling
uses [`jiff`](https://github.com/BurntSushi/jiff) 1.1, which is actively
maintained; the previous `chrono` dependency (flagged by `RUSTSEC-2026-0543`
as unmaintained) has been removed.

## License

MIT. See [LICENSE](LICENSE).

## Layout

- `herdr-plugin.toml` — Herdr plugin manifest
- `scripts/` — plugin pane entrypoints (`open-standup.sh`, `show-standup.sh`,
  `show-diff.sh`)
- `skills/herdr-scrum/` — portable Agent Skill for driving the board from an agent
- `src/domain/` — board/item/sprint types and the state machine
- `src/store/` — SQLite schema, migrations and repository
- `src/service/` — start, edit and metadata-badge workflows
- `src/herdr/` — typed client for the Herdr CLI
- `src/tui/` — ratatui board
- `src/commands/` — CLI subcommands
