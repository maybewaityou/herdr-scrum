# Commands

[← README](../README.md) · **English** | [简体中文](commands.zh-CN.md)

## Choose a board

The global `--board <slug|id>` selects a board; without it you get the board of the
repository you are in, which is created on first use. Commands that only read, such as
`item list`, and dry runs create neither a board nor the database.

- Repositories are told apart by their path. Of two with the folder name `api`, the
  first gets the slug `api` and the next one `api-2`. A name without any ASCII letter
  or digit, such as a Chinese one, gives `default`, `default-2` and so on, while the
  board itself shows the name of the folder. `herdr-scrum boards` lists them all, and
  how each of them stands; so does [`o` on the board](board.md#all-boards).
- When you move a repository, its board follows, and the first command there says so
  in one line, also if you select the board with `--board` or `default_board`. It goes
  by the exact folder name, so a renamed folder gets a new board. An archived board
  does not follow.
- `boards` and `doctor` mark the boards whose directory no longer exists.

With `default_board = "my-repo"` in the [configuration](configuration.md), commands
without `--board` use that board instead, wherever you are.

## Commands by example

Run `herdr-scrum --help` for the full command list.

A command finishes its work even if nobody reads all of its output, as with
`herdr-scrum doctor | head -1`, and its exit status only tells whether the work was done.
If the output cannot be written for another reason, such as a full disk, the command also
finishes its work, but then reports an error.

```bash
# Board (press ? for the full key binding reference · q back / quit · hjkl nav ·
#        y your turn · o all boards · n new · s start · f focus · v review ·
#        D diff · m move · d done · / filter · r reload)
herdr-scrum board
herdr-scrum --board demo board

# Items
herdr-scrum item new "Fix login timeout" --points 3
herdr-scrum item new "Make the sync safe to repeat" --points 5 --difficulty hard
herdr-scrum item new "Write spike notes" --kind spike --sprint backlog
herdr-scrum item new "Cache the build in CI" --kind infra
herdr-scrum item list
herdr-scrum item list --status review --json
herdr-scrum item show S-1
herdr-scrum item move S-1 ready
herdr-scrum item move S-1 in-progress
herdr-scrum item move S-1 review
herdr-scrum item move S-1 review --summary "Added a retry; tests pass"   # Completion Report
herdr-scrum item move S-1 review --summary-file -   # read the summary from stdin
herdr-scrum item move S-1 review --summary "..." --follow-up "Uploads above 1 GB are slow"
herdr-scrum item steps S-1 2/5          # how far the agent is (see working-with-agents.md)
herdr-scrum item check S-1              # run the Definition of Done checks (In Progress or Review)
herdr-scrum item test S-1 -- ./measure.sh   # the agent waits for it (see working-with-agents.md)
herdr-scrum item move S-1 done
herdr-scrum item block S-1 --reason "need API key"
herdr-scrum item unblock S-1

# Independent agent review (human-requested; see review-and-merge.md)
herdr-scrum item review start S-1 --agent claude
herdr-scrum item review show S-1
# The reviewer agent records its own verdict with the token from its brief:
herdr-scrum item review finish S-1 --verdict approved --note "tests pass" \
  --criteria-json '[{"index":1,"met":true,"note":"tested by hand"}]' --token <token>
herdr-scrum item review cancel S-1

# Follow-ups: what agents left for later (see review-and-merge.md)
herdr-scrum follow-up list              # --all includes those you have dealt with
herdr-scrum follow-up file 3            # put it into the Product Backlog
herdr-scrum follow-up dismiss 4

# Review -> Done finalization (when [finalize] is configured)
herdr-scrum item move S-1 done          # starts the finalizer agent, item stays Review
herdr-scrum item move S-2 done          # waits in the merge queue while S-1 is merged
herdr-scrum item finalize show S-2      # how many items are ahead
herdr-scrum item finalize cancel S-2    # out of the queue, or stop the merge
herdr-scrum item move S-1 done --force  # skip merge/cleanup and accept immediately

# Dependencies: S-2 waits for S-1
herdr-scrum item depend S-2 --on S-1
herdr-scrum item undepend S-2 --on S-1
herdr-scrum item list --ready            # Ready items that are free to be worked on
herdr-scrum item move S-2 in-progress --force   # override the guard

# Bulk move (one transaction) and manual order within a priority group
herdr-scrum item move --to ready --key S-1 --key S-2
herdr-scrum item rank S-2 --top
herdr-scrum item rank S-2 --after S-1

# Filters: kind, label (repeatable), priority, difficulty, full-text, limit
herdr-scrum item list --kind bug --label api --priority 2 --text timeout --limit 20
herdr-scrum item list --difficulty easy
herdr-scrum item list --overdue

# Assign items to your other machines (names: lowercase letters, digits, hyphens)
herdr-scrum item new "Build the installer" --machine mini
herdr-scrum item edit S-1 --machine mini
herdr-scrum item edit S-1 --clear-machine
herdr-scrum item list --machine mini
herdr-scrum item start S-1 --on mini   # start its agent there (see machines.md)
herdr-scrum item take-back S-1   # from the machine that works on it

# Connect your computers through a hub (see machines.md)
herdr-scrum hub connect -          # paste the connection code
herdr-scrum hub status             # who is online
herdr-scrum hub invite mini        # a code for another computer
herdr-scrum hub revoke mini
herdr-scrum hub disconnect
herdr-scrum boards share           # let your other computers see this board
herdr-scrum boards unshare
herdr-scrum boards join            # on another computer, in its clone: show the board there
herdr-scrum boards leave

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

# Edit fields, or open your editor with no flags
herdr-scrum item edit S-1 --title "New title" --points 5 --priority 1
herdr-scrum item edit S-1 --difficulty easy
herdr-scrum item edit S-1 --clear-difficulty
herdr-scrum item edit S-1 --external-ref github:owner/repo#123
herdr-scrum item edit S-1 --base-branch main
herdr-scrum item edit S-1 --clear-base-branch
herdr-scrum item edit S-1          # opens your editor

# Parent / subtask hierarchy (any item may be a parent)
herdr-scrum item new "Add pagination" --parent S-3
herdr-scrum item edit S-4 --parent S-3
herdr-scrum item edit S-4 --clear-parent

# Start a Ready item as a tab + agent (dry-run first)
herdr-scrum item start S-1 --agent claude --dry-run
herdr-scrum item start S-1 --agent claude
# Start several items at once, one agent each
herdr-scrum item start S-1 S-2 S-3
# Start now what can start, and the rest once its dependencies are Done and there is room
herdr-scrum item start S-1 S-2 S-3 --queue
herdr-scrum item unqueue S-3            # it stays Ready
# Native agent args are the value of --agent-arg (they may start with -); repeat it for more
# than one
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

# Push what is merged, after one confirmation (see review-and-merge.md#push-what-is-merged)
herdr-scrum push --dry-run
herdr-scrum push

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
herdr-scrum report flow --sprint sprint-1 --format json --out flow.json    # stage times, by machine, merge capacity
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
herdr-scrum boards delete demo                  # with all its data; asks first
herdr-scrum config list                         # every setting and its value (see configuration.md)
herdr-scrum config template                     # a config.toml to copy settings from
herdr-scrum doctor
```

## Items

### New items and their sprint

`item new` joins the active sprint by default (`--sprint auto`); use `--sprint backlog`
to keep an item in the product backlog.

### Kind

`--kind` says what kind of work an item is, with `item new`, `item edit` and `item list`. The
board has names of its own for some of them:

| `--kind` | On the board | What it is |
|---|---|---|
| `story` or `feature` | feature | something that users can do or see afterwards, and could not before |
| `bug` or `fix` | fix | something that does not work as it should |
| `infra` | infra | a change to what the work itself needs: tools, CI, builds, deployment |
| `task` | task | work that is none of the others; the default |
| `spike` | spike | an investigation, whose result is an answer |
| `improvement` | improve | a change to how the team works, such as an [action item](sprints.md#retrospective) of a retrospective |

- `feature` and `fix` are other words for `story` and `bug`, also in a
  [plan](sprints.md#plan-a-sprint-from-a-file). They are stored as `story` and `bug`, which is
  what `item list`, `item show`, the exports and `--json` say.
- A [card](board.md#cards) has the kind before its title, and the [swimlanes](reports.md#swimlanes)
  can group by it.
- It has no effect on points, velocity or the order of the items.

### Difficulty

An item can say how hard it is to get right, while its points say how much work it is: a long
but obvious change is easy, and a short one in concurrent code can be hard.

| Difficulty | When |
|---|---|
| `easy` | one look tells how to change it |
| `medium` | the way to do it is clear, and it takes code and tests |
| `hard` | it has to be designed first, spans several modules, or involves concurrency, migrations or protocols |

- `--difficulty` sets it with `item new` and `item edit`, and `item edit KEY
  --clear-difficulty` takes it away. So do the [forms of the board](board.md#forms), and a
  [plan](sprints.md#plan-a-sprint-from-a-file). Agents that split requirements with the
  [planner](sprints.md#sprint-planner) or the skill give every item one.
- You can leave it out. An item without one counts as medium, so `item list --difficulty
  medium` lists it as well.
- `item show`, the details and the exports say how hard an item is, and a
  [card](board.md#cards) has a mark for it. `item list` has a column `DIFF` if one of
  the listed items has a difficulty. With `--json`, only an item that has one has the field
  `difficulty`.
- It has no effect on points, capacity, velocity, reports or the order of the items.
- It stays in a [backup](#backup-and-restore) and on [another
  board](#move-an-item-to-another-board).

### Edit items

`item edit` changes an item in any status, with flags or in [your
editor](board.md#your-editor), which `e` on the board opens as well. A field and its
`--clear-*` flag cannot be given in the same edit. `--base-branch BRANCH` records the
[Base Branch](working-with-agents.md#base-branch) on the item, and `--clear-base-branch` forgets
it so the setting applies again; the item's branch and the work on it stay, and the next start or
dispatch continues from the new Base Branch. The history says what each
edit was about, in `item show` and in the details:

- `changed: points, acceptance` names the fields. `changed by an agent: acceptance` says that the
  edit came from the Herdr pane of an agent that works for a board: one that was started on an
  item, a Reviewer or a Finalizer. Every other edit counts as yours, also one that you have an
  agent of your own make.
- If the description or the acceptance criteria have changed, the history keeps the text from
  before. In `item show KEY --json`, the event has it in `edit.before`, `null` if there was none,
  and `edit.by_human` says whether the edit counts as yours. A [backup](#backup-and-restore) has
  both.
- `fields updated` is an edit that has changed nothing, or one from before the history said more.

What has changed after the work on an item began is [shown to its
Reviewer](review-and-merge.md#changed-criteria).

### Move and order items

The state machine is strict: `Ready → In Progress → Review → Done`.

`item move --to STATUS --key KEY ...` moves several items in one SQLite transaction; an
illegal transition rolls the whole batch back. `item rank` reorders inside the same
status + priority group (`--top` or `--after KEY`), and the TUI `[` / `]` keys do the
same in Backlog, and in Ready for what is not in the start queue. The board sorts [everything
else in its own way](board.md#columns), and `item list` keeps the rank order there.

### Filter the list

`item list` can filter by `--kind`, `--label` (repeatable, all must match),
`--priority`, [`--difficulty`](#difficulty), `--machine`, `--text` (key, title, description, acceptance, external ref,
labels) and `--limit`.

`item list --ready` shows the Ready items that are free to be worked on here: their
[blockers](#dependencies) are all finished, and they are neither in the [start
queue](working-with-agents.md#items-that-start-by-themselves) nor assigned to
another [machine](#machines). With `--machine` as well, it shows those of that machine.
`--status ready` shows all of them. The column `START` says `queued` for an item in the start queue and `starting` while
its agent is being started; with `--json`, every item has the same `queued_start` as in
`item show --json`, which is `null` outside the queue. So has every item of
`sprint current --json`.

### Dependencies

`item depend` records a static blocker relationship between two items. A [sprint
plan](sprints.md#plan-a-sprint-from-a-file) writes the dependencies of its new and reused
items in the same transaction; use `item depend` for items that are already on the board.
Moving an item to
In Progress or starting it is refused while any blocker that is not archived is not Done or
Cancelled; an archived blocker no longer counts as open.
`--force` overrides the guard in the CLI, and a [queued
start](working-with-agents.md#items-that-start-by-themselves) waits until they are Done and
merged. You can still accept such an item;
[Automatic Acceptance](review-and-merge.md#automatic-acceptance) leaves it to you.
Self-dependencies and cycles are rejected; adding a dependency that already exists does
nothing. This is separate from the runtime
`Blocked` status: a dependency is a planning relationship, not an agent or human block.
`item show` reports `blocked_by` and `blocks`; the TUI marks blocked cards with `⛓`, lists
both directions in the details panel, and refuses the `m` move to In Progress while a
blocker is open.

In the TUI, `a` does the same for the selected item. It lists the other items of the
board with key, status and title: first what the item depends on already, then the
unfinished ones. Type to filter by key or title, choose with ↑/↓ and press `Space` to
add or remove the dependency; it is saved at once. If the text is the key of an item in the
list, the cursor is on that item, whatever else matches: `S-3` and `Space` change the
dependency on S-3, also if S-30 is further up. Upper and lower case are the same, and so are
blanks around the key. With any other text, the cursor is on the first match. A choice that
would close a cycle is refused, and the list names the item that already waits for this one.
`Ctrl-U` clears the filter, Enter or `Esc` closes the list.

### Machines

An item can be assigned to one of your machines, so that you see on the board which computer
it is meant for, and [starting it](machines.md#start-an-item-on-another-machine) starts its
agent there.

- `item new --machine NAME` and `item edit KEY --machine NAME` assign it, and
  `item edit KEY --clear-machine` cancels that. On the board, `M` does the same for the
  selected item, or for all marked ones. It offers the names that the board has used, also
  those that are only in the history of its items. Typing filters them, and a name that is
  not among them is a new machine. If this computer is [connected to a
  hub](machines.md#assign-items), only the machines there can be chosen.
- A name has 1 to 32 lowercase letters, digits or hyphens, such as `mini` or `mac-studio`.
- `item show`, the details and, below the title, the [card](board.md#cards) show the machine.
  `item list` has a column `MACHINE` as soon as one of the listed items has one. With
  `--json`, `machine` is the name or `null`.
- Each assignment, change and cancellation is in the history of the item.
- An item that is assigned to another machine never starts here by accident: it starts there,
  or not at all if this computer is not connected to a hub. To do it here, cancel the
  assignment or start it with `--on` and the name of this computer. For items without a machine,
  you can [let the queue choose one](machines.md#let-the-queue-choose-the-machine). On a shared
  board, one that is started without a machine [gets that of this
  computer](machines.md#items-without-a-machine).
- While another machine works on an item, its assignment cannot be changed. `item take-back`
  [takes the item back](machines.md#take-an-item-back).
- An item that waits in the [start
  queue](working-with-agents.md#items-that-start-by-themselves) or is linked to an agent
  here cannot be assigned to another machine. Moving it by hand is still possible. One that
  waits there for another machine keeps that machine until you take it out of the queue.
- A [plan](sprints.md#plan-a-sprint-from-a-file) can assign items as well, and an item keeps
  its machine in a backup and on [another board](#move-an-item-to-another-board), unless it only
  has it [because it was started there](machines.md#items-without-a-machine).

### Parents and subtasks

Any item can be a parent for another (no extra `kind` is introduced).
`item new --parent KEY` and `item edit --parent KEY` / `--clear-parent` set or
clear the link; self-parenting and cycles are rejected. `item show --json`
returns `"hierarchy": {"parent": "...", "children": [...]}`, and the TUI
details panel lists `parent` / `children` for the selected item. Archiving a
parent does not archive its children.

### Archive

`item archive` soft-archives an item: it stays in the database and its events
remain, but it is hidden from lists, the board, standup and exports. Archiving
also releases any managed Herdr tab/badges and clears the link, so an agent
does not keep running unnoticed. Archiving an in-flight item (Ready, In
Progress, Blocked or Review) prints a warning, because it leaves sprint
accounting. The warning names the
[column](working-with-agents.md#when-an-agent-waits-for-you-in-review) the item is in, so
an item that waits in Review is called Blocked. If clearing the link fails, the item
stays archived and the command prints a warning; `--json` still succeeds.
`item unarchive` makes it visible again.
Archived items are still returned by `item show`, included in `backup`, and
excluded from `item list --ready`. Boards archive the same way: an archived
board is skipped by repository auto-resolution (use `--board <slug>` or
`boards unarchive` to reach it). To get rid of a board and its data for good,
[delete it](#delete-a-board).

### Move an item to another board

`item transfer` copies or moves an item to another board. The new item starts
in the target board's product backlog and keeps kind, title, description,
acceptance, priority, points, difficulty, labels, external ref, due date,
estimate, time spent and the [machine](#machines) that it is assigned to. Links,
events, dependencies, hierarchy and sprint membership are **not** copied.
`--copy` leaves the source visible, and does not assign the copy to a machine
that [does not take it](machines.md#which-machines-get-new-items), which the
output says; without it the source is archived (its history stays) and records
a `moved_to_board` event. The target board must exist and must not be archived.

### Due dates and time

`--due` accepts `YYYY-MM-DD` and is rejected when it does not parse. Other ways to write a
date that it can read, such as `20270131` or `2027-01-31T10:00`, are saved and shown as
`2027-01-31`, also when you enter them in the editor.
`--estimate` / `--spent` are minutes; clear them with `--clear-due`,
`--clear-estimate`, `--clear-spent`. `item show` prints all three. Overdue
items are marked on [TUI cards](board.md#cards) and in the details panel; `item list
--overdue` filters them on the CLI. Done and Cancelled items are not shown as overdue.

## Export and import

`export` renders the board as Markdown, JSON, CSV or HTML; `--out` writes a
file. `--include-events` adds the event history to JSON exports. An item's status is
that of its [column](working-with-agents.md#when-an-agent-waits-for-you-in-review), as
on the board; JSON names the waiting agent in `waiting`. Markdown lists the six board
columns and, when there are cancelled items, ends with a `## Cancelled` section for
them; JSON, CSV and HTML include them too.

`import markdown` reads unchecked `- [ ]` / `* [ ]` bullets into backlog items. `import
github` uses `gh issue list` (install `gh` and run `gh auth login`); open issues become
tasks (labeled `bug` becomes a bug), keep their labels, store `github:owner/repo#N` in
`external_ref`, and skip issues already imported by that ref. Issue bodies are treated
as untrusted external text: they are stored in the description with a warning header and
truncated at 8000 characters. Both importers support `--dry-run`, `--json`, `--sprint
auto|current|backlog` and report imported keys, skipped refs and truncated bodies.

## Backup and restore

`backup` writes the versioned JSON backup format, with the board as it is at one moment: its
items with their events, dependencies and follow-ups, every sprint with its
[burndown](reports.md#burndown) and [what joined or left
it](sprints.md#timebox-scope-and-flow), and the Product Goals; `--out` writes a file. A file
that does not exist yet or is a regular file is there as a whole or not at all: the backup goes
into a temporary file beside it, which is renamed over it, so a full disk or a killed process
leaves an earlier file of that name as it was. A symbolic link, pipe or device is written
through directly. If a process was killed while it wrote to `--out`, the temporary file it left
is deleted by the next write to the same target once it is ten minutes old; other files and
newer temporary files stay.
`restore` inserts a backup into a fresh board named by `--as-slug`; the slug must not
already exist, and must be one that herdr-scrum makes: lowercase letters, digits and single
hyphens in between, such as `herdr-scrum`. Every item key in the backup must be `S-` followed by
digits, such as `S-12`. `restore` and `--dry-run` refuse either and name the value, without
writing anything. Slugs and keys already in a board stay as they are. `--repo-root` overrides
the saved repository path, and `--dry-run` validates and prints counts without writing.

A restored board does without the following:

- **Agents**: the links to Herdr workspaces, panes, tabs and agents, and how far an agent has
  come with its steps. Run `item start` again after restoring. A backup written while an agent
  was [Waiting for Approval](working-with-agents.md#when-an-agent-waits-for-you-in-review) in
  Review does not keep the wait: restore ends it at that moment, so `report impediments` does
  not show an open block.
- **Queues, checks, reviews and merges**: what waits in the start queue or the [merge
  queue](review-and-merge.md#one-merge-at-a-time), and the results of checks, reviews and
  merges. The history still says how they ended.
- **Other machines**: whether the board is [shared](machines.md#share-a-board), what was
  dispatched to them and what has arrived from them. An item stays assigned to its machine.
- **The state of the board itself**: it is not archived, and it does not know which
  [reminders](facilitator-and-notifications.md) you have already had.
- **What is not in the database**: the configuration, texts that you have not saved, and the
  files of the repository, such as requirements documents.

Backups from older versions can still be restored. If one has no burndowns yet, its sprints
have none afterwards, and when its active sprint closes, what joined or left it before the
backup does not count as a change of its scope. A Rework keeps the commit that was returned,
also after a restore, so Automatic Review does not judge the same commit twice; older backups
without it restore as usual.

Automatic backups are written by `sync` (including `--watch`) and when the TUI
starts, when `[backup] dir` is set and the interval has elapsed. Files are
named `board-<slug>-<YYYYMMDD-HHMMSS>.json`, use the same format as `backup`,
and the newest `keep` files are retained. A file only gets this name once it is complete.
Until then it ends in `.tmp`, and what is left of one that could not be finished, for example
because the process was killed, is deleted by a later `sync`. The backup before a schema upgrade is a
different one: see [Go back to an older version](updating.md#go-back-to-an-older-version).

```toml
[backup]
dir = "/path/to/backups"   # omit to disable automatic backups
interval_hours = 24        # 1..=720
keep = 7                   # 1..=100
```

## Delete a board

`boards delete <slug|id>` deletes a board with everything that belongs to it: items,
history, sprints, Product Goals, reviews, follow-ups and what you wrote in [your
editor](board.md#your-editor) or a form but did not save. The board has to be named, also in its
own repository. An archived board can be deleted, and so can one whose directory no longer
exists.

The command shows the board, its repository, how many items and sprints it has, and each
text that was never saved with its file: no backup has these texts. Then it asks for the
slug. `--yes` skips the question; without a terminal it is required.

- With `[backup] dir` set, a last backup is written there first. The command prints its
  path and the `restore` command that brings the board back, without what a
  [restore](#backup-and-restore) leaves out.
- Without it there is no backup, and the board cannot be restored. The command says so
  before it asks.
- `--with-backups` writes no backup and deletes the automatic backups of this board as
  well. Files that you wrote with `backup --out` stay, and so do the copies of the whole
  database from [before an upgrade](updating.md#go-back-to-an-older-version), which still
  have the board in them.

It is refused while an item is linked to an agent, is being checked, reviewed or merged,
or waits in the [merge queue](review-and-merge.md#one-merge-at-a-time), and while one of
the texts is open in an editor. The command names them all. It is also refused if the
configuration file cannot be read, because the directory for backups is not known then, and
for a [shared board](machines.md#share-a-board), until you run `boards unshare`, and where a
board of [another machine](machines.md#open-a-board-on-another-machine) is shown, until you run
`boards leave`.

A window that has the board open [says that it is deleted](board.md#all-boards), and a
[`sync --watch`](facilitator-and-notifications.md#sync---watch) on it ends.

The files, branches and worktrees of the repository stay, and so do workspaces that are
open in Herdr and the `[boards.<slug>]` settings, which `doctor` points out. The next
command in the repository that needs a board creates a new, empty one;
[archive](#archive) the board instead if you do not want that.
