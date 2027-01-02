# Sprints

[← README](../README.md) · **English** | [简体中文](sprints.zh-CN.md)

## Run a sprint on the board

The board can run the whole sprint loop without the CLI:

- `S` opens the sprint form: days, goal and a **start now / plan only** mode.
  When a sprint is already active the form defaults to plan only; Enter on
  `[ Start sprint ]` or `[ Schedule sprint ]` submits
- `E` edits the active sprint, or the planned one you are viewing (name, days,
  goal)
- `X` asks for confirmation, then closes the sprint (shows done points, how
  many unfinished items return to the backlog, and how many stay archived)
- `P` toggles the selected item between the active sprint and the backlog. With
  marked items it moves [all of them](board.md#several-items-at-once)
- `a` chooses what the selected item [depends on](commands.md#dependencies)
- `V` chooses [what the board shows](board.md#what-the-board-shows), such as a past sprint
- `G` opens the [sprint planner](#sprint-planner)

## Sprint planner

`G` opens a full-screen, multi-turn requirements chat. Type what the sprint
should achieve; the assistant asks clarifying questions. When the requirements
are clear, press `Ctrl+G`: the assistant is asked for a strict JSON plan, and a
preview opens with the goal, timebox and work items. The message box at the bottom
keeps its line being typed and its frame also in a low window; the conversation above it
gives up the room.

- `y` / Enter starts the sprint and writes its new items, reused items, Sprint
  Goal items and the link to the requirements document in **one SQLite
  transaction**, so a bad plan cannot leave an empty sprint behind; if any of
  these writes fails, nothing stays and the planner says why
- `n` / Esc returns to the conversation to refine it
- `Ctrl+L` clears the whole conversation and starts a fresh headless session
- Esc closes the planner but keeps the conversation; `G` reopens it. A message
  that you have not sent yet is discarded, so Esc [asks first](board.md#esc-in-a-form).
  Accepting a plan closes the planner too; a message that you have not sent yet is kept as a
  draft for the next time it opens.

The planner refuses to generate while a sprint is already active; close it
with `X` first. It does not start Herdr agents: each turn runs the selected
headless planner with the conversation, the board metadata, the unsprinted
backlog, and (when installed) the text of the adopted workflow skill, with
write-capable tools disabled. When the plan sets an item's `existing_key`,
accepting the preview moves that backlog item into the new sprint instead of
creating a duplicate. Only open, unsprinted items are offered for reuse, and a
plan that reuses an item that is missing or is Done or Cancelled is refused when
the plan arrives. A reused item keeps the points it has on the board: the preview
shows those points and counts them in the total, and warns when the plan wrote
different points that will not take effect. The preview also shows any
[warning](machines.md#which-machines-get-new-items) that the plan would give, such
as a reused item that becomes too hard for its machine, and it stays in the status
after you accept.

### Requirements workflow skills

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
transaction; if it cannot be saved, the directories that had to be made for it
are removed again if they are still empty, and the preview stays open so you can
fix the problem and retry. If writing the board then fails, the document is
removed again, and so are `docs/requirements` and `docs` if the plan created them. The document
goes into a temporary file beside its target, which is renamed to its name, so a failed write
leaves no partial file; a temporary file that a killed save left is deleted by the next save of
any requirements document once it is ten minutes old, while other files and newer temporary
files stay.
Each backend runs without write-capable tools (`pi`/`omp`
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

### Planner backend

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

## Plan a sprint from a file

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
      "difficulty": "medium",
      "labels": ["api"],
      "description": "What to do",
      "acceptance": "- How to verify it\n- One list item per criterion",
      "existing_key": null,
      "id": "api",
      "depends_on": []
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
  Cancelled items cannot be reused. A reused item keeps the points it has on the
  board; a `"points"` in the plan does not change them. `--json` prints new and
  reused items as `item show --json` does, so a reused item that
  [waits in Review](working-with-agents.md#when-an-agent-waits-for-you-in-review) is `blocked`
  with `waiting`.
- `"id"` gives an item a short name that only this plan knows, and `"depends_on"` lists what
  the item waits for: the `"id"` of an item in the plan or the key of an item on the board,
  for example `["csv", "S-20"]`. An item with `"existing_key"` can also be named by its key.
  A repeated `"id"`, an unknown name, a self-dependency or a cycle rejects the whole plan,
  and the error names the item.
- Dependencies are written with the sprint and its items in one transaction, so when one
  of them is wrong nothing is written. An item with `"existing_key"` keeps its existing
  dependencies and only gains new ones. A plan without these two fields behaves and prints
  as before.
- Set `"machine": "mini"` to assign an item to a [machine](commands.md#machines), also one
  that is reused. Without it, a new item has no machine and a reused one keeps its own.
- `"kind"` is one of the [kinds](commands.md#kind) that `--kind` takes, and `task` if you leave
  it out.
- `"difficulty"` is `easy`, `medium` or `hard`, see [Difficulty](commands.md#difficulty). A
  reused item keeps its own without it, and has none any more with `"none"`. If the plan
  changes a reused item's difficulty so that it is too
  [hard](machines.md#which-machines-get-new-items) for its machine, it is still saved; the
  preview, the applied plan and `warnings` of `--json` warn.
- `--dry-run` validates and prints the preview without writing anything,
  including which items would be reused and what each item waits for. A reused
  item shows the points it has on the board and counts with them in the total;
  when the plan writes different `"points"` for it, those do not take effect and
  are shown as `ignored_points`, with a warning. It checks the sprint name as
  applying would: trimmed, not empty and not already used, and refuses a reused
  item that is missing, Done or Cancelled, as applying and the board's planner
  preview do.
- The dry run, in text or with `--json`, and the board's plan preview show each item's
  `"id"` and dependencies. Applying with `--json` adds `depends_on` to items that wait for
  something, resolved to their keys.
- Without `--dry-run`, the document is written first, then the sprint and its
  items, its dependencies, its Sprint Goal items and the document link are written in one
  SQLite transaction. If the document cannot be saved, nothing is written to the board
  and the directories that had to be made for it are removed again if they are
  still empty; directories that were there before stay. If writing the board
  fails, nothing stays and the document is removed again, together with
  `docs/requirements` and `docs` if the plan created them. New mode rejects an
  active sprint; append mode requires one.
- `--name` defaults to `sprint-YYYY-MM-DD`; `--days` overrides the plan's `days`.
  Append mode takes neither. A sprint name is trimmed and must not be empty or already used
  by another sprint, whether a sprint is started, scheduled, edited or started from a plan.

## Product Goal

Each board can carry one active Product Goal, the long-term objective the
backlog is ordered toward:

```bash
herdr-scrum boards goal set "The fastest way to review agent work"
herdr-scrum boards goal show            # active goal + history (--json)
herdr-scrum boards goal achieve --note "v1 shipped"   # or: abandon
```

A new goal can only be set after the active one is achieved or abandoned; its
text must not be blank. Closed goals stay as history (and in backups). The TUI header shows the
active goal (`◆`) if there is room, the sprint planner is asked to serve it, and `sprint
review` prints it.

## Sprint Goal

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

## Definition of Ready and refinement

```toml
[dor]
require_acceptance = true
require_points = true
# require_description = true
# require_dependencies_done = true   # every dependency Done, Cancelled or archived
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
complete the acceptance criteria, estimate the points, judge the
[difficulty](commands.md#difficulty) and, when the item is too large, propose a split. It shows the proposal and asks before writing
(`--apply` writes without asking; `--json` prints it for review, and after `--apply` its
`item` is what `item show --json` prints). The question is on
stderr, so you can still answer it with `| tee proposal.txt`; without a
terminal nothing is asked or written. Accepted acceptance criteria, points and difficulty
replace the item's, a suggested description only fills a missing one, and split
items are created in the backlog as children of the refined item. Everything else stays as it
is on the board, also what has changed while the planner was at work. If the acceptance
criteria, the points or the difficulty have changed in that time and the proposal would replace
them, it is refused and the message names them; run `item refine` again to refine the item as
it is now. A proposal is written as a whole or not at all. `--from FILE`
applies a hand-written refinement JSON without calling the planner; the file that `item refine
--json` prints works as it is, and a refinement that proposes nothing is refused.

`item estimate KEY [--runs 3]` asks several independent planner sessions for
a Fibonacci estimate and shows each answer, the range and the median, and
flags estimates that diverge by more than one step. It never writes the
points; you pick the number with `item edit KEY --points N`.

## Timebox, scope and flow

- **Close**: `sprint close` returns unfinished sprint items to the backlog and records
  velocity. Archived unfinished items are left archived (with their sprint and status
  intact) and reported separately instead of being reopened. Items that are at another machine
  are [taken back](machines.md#take-an-item-back), also when the sprint is cancelled.
- **Cancel**: `sprint cancel --reason "..."` ends the active sprint early when
  its goal became obsolete. Unfinished work returns to the backlog (with a
  `sprint_cancelled` event), Done work stays with the sprint, and the sprint
  records no velocity, so forecasts and `report velocity` ignore it. A closed or
  cancelled sprint cannot be edited; `sprint edit` says which one it is.
- **Scope changes**: joining or leaving a sprint is logged as
  `added_to_sprint` / `removed_from_sprint` events. Closing a sprint freezes
  the points added or removed after its first day, counted by local date
  (`scope_added_points`, `scope_removed_points`); sprints already closed keep
  the numbers recorded then. `sprint close` prints them and `report velocity`
  shows a *Scope change* column next to *Committed* (the final scope).
  Burndowns gain a scope column and a burnup chart (`report burndown`; the TUI
  `B` chart adds a scope line), so added work is not mistaken for slow work.
- **Timebox**: an active sprint past its end date is flagged in the TUI header (`overdue
  Nd · X to close`) and by `sync` (`sync --watch` repeats it hourly; the background timer
  writes it to its log). The [Facilitator](facilitator-and-notifications.md#facilitator)
  notifies you of it once a day. With

  ```toml
  [sprint]
  auto_close = true      # close overdue sprints from sync / the TUI
  # forecast_sprints = 3 # closed sprints averaged for forecasts
  ```

  the overdue sprint is closed automatically instead.
- **Forecast**: `sprint start` prints the average velocity of the last closed sprints
  and suggests it as capacity (`--json` → `forecast`), and the sprint planner is told to
  size the plan to it.

## Capacity and WIP limits

`sprint start`, `sprint schedule` and `sprint edit` accept `--capacity N`
(story points); `sprint edit --clear-capacity` removes it. Capacity is shown
by `sprint current` but does not block anything. WIP limits are configured in
`[wip_limits]`; exceeding them prints a warning on `item move`, a plain `item start`
(without `--queue`) and `item unblock`, and in the TUI status line, but never blocks
them. Archived items do not count. Warnings, the board and the [start
queue](working-with-agents.md#items-that-start-by-themselves) all use one count, see
below. Only the start queue keeps to `in_progress`: it starts the next item once the
count on its machine is below the limit.

```toml
[wip_limits]
in_progress = 4
review = 5

[wip_limits.machines]
mini = 2
```

- `in_progress` is how many items of a board may be at work on each of your
  [machines](commands.md#machines), because agents only slow each other down on the same
  computer. `[wip_limits.machines]` gives a machine a number of its own, which can also be
  the one that this computer has in the [hub](machines.md).
- The count is the same everywhere, on this computer and on another machine: the items In
  Progress there, plus those that will be in a moment. On this computer those are the items
  whose agent the start queue is starting; on another machine, the items dispatched there
  that have not started yet.
- Items that are not assigned count for this computer, like those that are assigned to it.
  Without a hub this computer has no name, so every assigned item counts for the machine that
  it names. If nothing is assigned to another machine, the limit is that of the whole board.
- A move warns about the machine of the item that you move. The status line lists every
  machine with too many items, others by name: `WIP over: In Progress mini 3/2`.
- A plain `item start` and `item unblock` warn about the machines of their items, once for
  each machine in a batch, and the board shows the warning after `s` and `u` too. When the
  count includes items that have not started yet, the warning says so: for another machine,
  `mini has 2 item(s) In Progress or on their way; the WIP limit there is 1`; here,
  `In Progress has 2 item(s), including those still starting; the WIP limit is 1`.
  `--queue` keeps to the limit and does not warn. When the agent of an item dispatched to
  this computer runs `item unblock` here, nothing is said: its main machine keeps the
  count.
- `review` counts the whole board, because all items are reviewed on this computer.

## Sprint Review and Retrospective

When a sprint closes while the TUI is open, the board asks whether to hold its Sprint
Review now, and once that is written, whether to go on with the Retrospective. You can
skip either. `I` and `T` open them at any time, for the sprint you are viewing (`V`) or
else for the active or last closed one.

### Sprint Review

`sprint review [--sprint NAME]` collects the sprint's Increment into
`docs/review/<sprint>.md` (`--out PATH`, or `--print` for stdout; an existing document is
kept unless `--force`). Only Done items that meet the Definition of Done are part of the
Increment; Done items whose DoD failed, or that were forced past the gate, are listed
separately under *Not in the Increment*. Each entry shows the merged branch and the
base-branch commit recorded by the finalize gate. Unfinished items and feedback show the
status of their [column](working-with-agents.md#when-an-agent-waits-for-you-in-review),
as on the board: Blocked while one of the item's agents waits in Review. `--feedback
"..."` (repeatable) turns
each piece of stakeholder feedback into a Product Backlog story (`external_ref =
review:<sprint>`, label `feedback`). *Follow-ups* lists what agents left for later on the
items of the sprint and you have not [decided about](review-and-merge.md#follow-ups). The
TUI `I` key opens the same review; `a` adds feedback and `w` writes the document, asking
first if there is one already. The document and the feedback it adds to the Product Backlog
change together or not at all: the whole document is written to a temporary file before the
board changes are committed, and only renamed into place afterwards; if the document cannot
be written, neither changes, an existing document stays as it was, and writing again does not
add the same feedback twice. If the final rename fails and the board changes cannot be taken
back, the command and the board say both reasons and what stayed on the board. The overlays
wrap a long message and scroll it with the document, so it can be read in full, with
PageUp/PageDown also while you type feedback; a new message returns the view to the top so
that it is visible. If the review cannot be rebuilt after you add feedback, the board shows
both whether the feedback was saved or why it was not, and why the rebuild failed. With

```toml
[sprint_review]
tag = true             # tag the base branch when a sprint closes
# tag_prefix = "sprint/"
```

closing a sprint tags the base branch (`[worktree] base_branch`, else the
current branch) as `sprint/<name>`, anchoring the Increment.

### Retrospective

`retro write` writes the Retrospective to `docs/retro/<sprint-name>.md` (or
`--out`). It starts with what the board recorded: dates, goal, capacity, committed
points, velocity, remaining points at close, completed and returned items, every
Rework and Impediment with its reason, and the time in each stage. A cancelled
sprint records no velocity, so its Retrospective has no Velocity line. The sections
"What went well / What to improve / Action items" are for your notes. An existing
file is not overwritten unless `--force`; `--edit` opens it in [your
editor](board.md#your-editor) when running in a terminal. The document and the
selected actions it puts into the Product Backlog change together or not at all: the
whole document is written to a temporary file before the board changes are committed,
and only renamed into place afterwards; if the document cannot be written, neither
changes, an existing document stays as it was, and writing again does not add the same
action twice. If the final rename fails and the board changes cannot be taken back, the
command and the board say both reasons and what stayed on the board, and your notes are
kept. The overlays wrap a long message and scroll it with the document, so it can be read
in full; a new message returns the view to the top so that it is visible.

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
choose whether to overwrite or keep it.

You can write the notes without a keyboard too: a click or tap on `e Edit` opens them in
the [text box](board.md#the-text-box), where `[x]` marks an action as in the editor. Tap
behind the `-` of a section and type. For a draft that nobody has edited yet, a click on
`w Write` opens the text box first. `[ Done ]` is enough there, also if you leave the draft
as it is. A draft that arrives while you write is added once the box or your editor closes. It is
saved right away, so if the board ends before that, your notes come back with the draft in them.

Notes you have not written yet come back with `T`, also after the board has ended, even
without a warning. They stay until `w` has written them, also if you have chosen to keep the
document that exists. To go back to what that has, press `x` or tap `[ Discard notes ]`, which is
there as long as some of your notes are not written. It asks first, and then shows the notes of the
document, or none if there is no document yet. Deleting all of your notes does the same the next
time you press `T`.

Retrospective action items are tracked work, not checkboxes in a document.
`retro add-action [--sprint NAME] "..."` creates an `improvement` item in the
Product Backlog (priority 2 by default, `external_ref = retro:<sprint>`);
`retro actions` lists the open ones (`--all` includes finished ones).
`retro write` lists open actions from earlier retrospectives first and the
sprint's own actions under *Action items*; they show the status of their
[column](working-with-agents.md#when-an-agent-waits-for-you-in-review), as on the board.
The sprint planner sees open
improvements and recommends pulling at least one into the next sprint.
`improvement` is also a regular [kind](commands.md#kind) for `item new --kind`.
