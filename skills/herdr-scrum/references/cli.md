# herdr-scrum CLI reference

This is the detailed companion to `SKILL.md`. Everything here is read-write
unless a command is marked otherwise. All commands accept the global flag
`--board <slug|id>` **before** the subcommand.

## Binary and state

- Binary name: `herdr-scrum`.
- State: `$HERDR_PLUGIN_STATE_DIR/scrum.db`; when unset,
  `~/.local/state/herdr/plugins/maybewaityou.scrum/scrum.db`. A debug build
  refuses to open that default database.
- Config: `$HERDR_PLUGIN_CONFIG_DIR/config.toml`; when unset,
  `~/.config/herdr/plugins/config/maybewaityou.scrum/config.toml`.
- The database is owned by the plugin. Never open, copy or edit it; use the
  CLI so the state machine and event history stay consistent.

## Board resolution

1. `--board <slug|id>` wins when present. An unknown value fails with
   `board not found: <value>`.
2. Otherwise `default_board` from `config.toml` wins when it exists.
3. Otherwise the CLI takes the current git root (`git rev-parse
   --show-toplevel`, falling back to the current directory) and looks for the
   board with that `repo_root`. In a linked worktree without a board of its own, or
   with an archived one, it takes the main checkout's board if that exists.
4. A board whose `repo_root` no longer exists belongs to a repository with exactly the
   same folder name that has no board: the repository has moved. `repo_root` is
   updated, and a `note:` on stderr says so once. That also happens in that repository
   when rule 1 or 2 has selected the board. Archived boards do not follow.
5. Otherwise the repository gets a new board. Its name is the folder name; its slug
   is made from the ASCII letters and digits in that (`default` if there are none),
   with `-2`, `-3` and so on if another board has it.

A board without a `repo_root`, for example a restored one, is found by its slug.

Consequences for agents:

- Commands that only read (`item list`, `sprint current`, `standup`, `report`,
  `export`, `backup`, ...) and dry runs create neither a board nor the database. Where
  there is none, they print what they would for an empty one.
- Do not derive the slug from the folder name: a second repository called `api` has
  the board `api-2`. Look it up with `boards --json`.
- Changing something in a linked worktree creates a board named after the worktree
  only if the repository has none yet. Use the main checkout or pin `--board`.
- Outside a repository, the board belongs to the current directory.
- `boards --json` lists `id`, `slug`, `name`, `repo_root`, `workspace_id`,
  `created_at`, `archived_at` and `repo_missing` (there is no directory at
  `repo_root`; the table says `(missing)`). It also has the numbers that the board shows
  once it is open:
  - `sprint`, the active one or `null`: `name`, `starts_on`, `ends_on`, `days_left` (1 on
    the last day), `days_overdue` (`null` in time) and `progress`, which is `{ "unit":
    "points", "done": 12, "total": 40 }`. Without any points in the sprint, `unit` is
    `items`.
  - `in_progress` and `blocked`: how many items `item list` has under this status, in the sprint
    or not.
  - `your_turn`: how many items wait for the human, which is not for an agent to act on.

  `shared` is `null`, or has the fields of `shared_boards` in [`hub status --json`](#hub), and
  `joined` is `null`, or has those of `joined_boards`: the board belongs to another machine.

## Item commands

| Command | Purpose |
|---|---|
| `item new <title> [flags]` | Create an item |
| `item list [--status S] [--sprint all\|current\|backlog] [--ready] [--not-ready] [--kind K] [--label L] [--priority N] [--difficulty D] [--machine NAME] [--text Q] [--limit N] [--include-archived] [--json]` | List items (`--not-ready`: misses a Definition of Ready rule) |
| `item show <key> [--json]` | One item with its Base Branch, its latest return for Rework, plus events and dependency keys |
| `item move <key> <status> [--force] [--json]` | Change status |
| `item move <key> review (--summary TEXT\|--summary-file FILE) [--follow-up TEXT ...] [--json]` | Move to Review with a Completion Report, and leave [follow-ups](#follow-ups) |
| `item move --to <status> --key K [--key K ...] [--force] [--json]` | Move several items in one transaction |
| `item rank <key> (--top\|--after KEY) [--json]` | Reorder inside the same status + priority group |
| `item edit <key> [field flags] [--json]` | Edit fields (no flags opens `$EDITOR`) |
| `item block <key> [--reason TEXT] [--json]` | Mark blocked and record a reason |
| `item unblock <key> [--note TEXT] [--json]` | Return a blocked item to In Progress |
| `item steps <key> <done/total> [--json]` | Say how far the work on an In Progress item is, such as `2/5` ([steps](#steps)) |
| `item focus <key> [--json]` | **Human-only**: jump in Herdr to the agent working on the item |
| `item link <key> [--workspace ID] [--tab ID] [--pane ID] [--agent NAME] [--json]` | Manual Herdr binding |
| `item unlink <key> [--json]` | Clear the Herdr binding |
| `item take-back <key>... [--json]` | **Human-only**: [take items back](#machines) from the machine that works on them, all or none |
| `item start <key>... [--agent KIND] [--on NAME] [--dry-run] [--force\|--queue [--anywhere]] [--json]` | **Human-only**: start a Herdr tab or worktree and an agent for each item, in parallel; with `--queue`, those that cannot start yet [start later](#start-queue), and with `--anywhere` on the machine that [the queue chooses](#the-queue-chooses-the-machine); with `--on`, on [another machine](#start-on-another-machine) |
| `item unqueue <key>... [--json]` | **Human-only**: take items out of the [start queue](#start-queue), also while their agents are being started |
| `item check <key> [--all] [--json]` | Run the Definition of Done checks of an In Progress or Review item in this terminal, once before you report; it stops at the first failure unless `--all`; it may first wait for [its turn](#check-queue); exits with an error if one fails or the run has no result |
| `item test <key> -- COMMAND...` | Run a command that the agent of an In Progress item [waits for in the background](#item-test), so that the board does not take the agent for stopped |
| `item take-in <key>` | Try again at once to bring what [another machine has finished](#reports-from-other-machines) into Review; it also happens by itself |
| `item review start <key> [--agent KIND] [--dry-run] [--json]` | **Human-only**: spawn an independent reviewer for a Review item |
| `item review test <key> --token T -- COMMAND...` | **Reviewer-only**: run a test for the review, so that the board knows that the reviewer [waits for it](#reviewer-tests) |
| `item review finish <key> --verdict approved\|rejected --token T [--note TEXT] [--criteria-json JSON] [--dod-json JSON] [--follow-up TEXT ...] [--json]` | **Reviewer-only**: record the verdict, with one per acceptance criterion and Definition of Done entry; an approval can leave [follow-ups](#follow-ups) |
| `item review cancel <key> [--note TEXT] [--json]` | Cancel the pending review round, or keep an item in Review that is about to be [accepted automatically](#automatic-acceptance) or waits in the [merge queue](#merge-queue) after that |
| `item review show <key> [--json]` | Review rounds, state, reviewer and notes |
| `item finalize start <key> [--agent KIND] [--dry-run] [--json]` | **Human-only**: accept a Review item and spawn its finalizer, or [queue](#merge-queue) it while another item is being merged |
| `item finalize test <key> --token T -- COMMAND...` | **Finalizer-only**: run a test of the merge, so that the board knows that the finalizer [waits for it](#finalizer-tests) |
| `item finalize finish <key> --token T [--note TEXT] [--json]` | **Finalizer-only**: merge the tested work, clean up, move to Done |
| `item finalize fail <key> --token T [--note TEXT] [--needs-rework] [--json]` | **Finalizer-only**: record a failure and stay in Review; with `--needs-rework` the item goes back to its agent if it was [accepted automatically](#automatic-acceptance) |
| `item finalize cancel <key> [--note TEXT] [--json]` | Cancel the pending finalize, or take the item out of the [merge queue](#merge-queue) |
| `item finalize show <key> [--json]` | Finalize rounds, place in the merge queue, merge refs, worktree and notes |
| `item rework <key> <reason\|--from-file FILE> [--agent KIND] [--agent-arg ARG] [--force] [--json]` | **Human-only**: return a Review item to In Progress and tell its agent why |
| `item prompt <key> <message\|--from-file FILE> [--capture [LINES]] [--json]` | Send a message to the linked agent, also if it works [on another machine](#agents-on-another-machine) |
| `item depend <key> --on BLOCKER [--json]` | Make `key` wait for `BLOCKER` |
| `item undepend <key> --on BLOCKER [--json]` | Remove that dependency |
| `item transfer <key> --to-board BOARD [--copy] [--json]` | Copy or move an item to another board |
| `item refine <key> [--from FILE] [--apply] [--json]` | **Human-confirmed**: planner suggests acceptance, points, difficulty and a split; `--apply` writes it. Without it, the human is asked on stderr, or nothing is written if stdin or stderr is no terminal. All of it is written or nothing. `--from FILE` takes a hand-written refinement or the saved output of `--json` as it is; a refinement that proposes nothing fails. It fails with `changed on the board in the meantime: acceptance` if somebody has changed what it would replace (`acceptance`, `points`, `difficulty`, `description`) while the planner was at work: run it again |
| `item estimate <key> [--runs N] [--json]` | Independent planner estimates with range/median; never writes points |
| `item archive <key> [--json]` | Soft-archive: hide but keep history and events |
| `item unarchive <key> [--json]` | Make an archived item visible again |

### `item new` flags

- `--kind story|task|bug|infra|spike|improvement` (default `task`; `infra` = tools, CI, builds,
  deployment; `improvement` = retrospective action). `feature` is the same as `story`, and `fix`
  as `bug`, here, with `item edit`, `item list` and in a plan; JSON always has `story` and `bug`
- `--priority 1..5` (default `3`, lower number is higher priority)
- `--points N`
- `--difficulty easy|medium|hard`: how hard it is to get right, not how much work it is. An
  item without one counts as `medium`, and its JSON has no `difficulty`. `SKILL.md` says how
  to judge it
- `--desc TEXT` (alias `--description`; may start with `-`)
- `--accept TEXT` (alias `--acceptance`; may start with `-`). Each Markdown list item
  is one criterion for the reviewer, the whole text if it has no list
- `--label TEXT` (repeatable)
- `--external-ref TEXT`
- `--parent KEY` (link the new item under an existing item)
- `--machine NAME` (assign it to a [machine](#machines))
- `--due YYYY-MM-DD`, `--estimate MINUTES`, `--spent MINUTES`
- `--goal-item` (the item directly serves the Sprint Goal)
- `--sprint auto|current|backlog` (default `auto`)
- `--json`

`auto` joins the active sprint when one exists, otherwise the item stays in
the backlog. `current` fails when no sprint is active. `backlog` always keeps
the item out of the sprint.

### `item edit` flags

`--title`, `--kind`, `--points`, `--clear-points`, `--difficulty`,
`--clear-difficulty`, `--priority`, `--desc`, `--clear-desc`, `--accept`, `--clear-accept`, `--label` (repeatable),
`--clear-labels`, `--external-ref`, `--clear-external-ref`, `--parent KEY`,
`--clear-parent`, `--machine NAME`, `--clear-machine`, `--base-branch BRANCH`,
`--clear-base-branch`, `--due`, `--clear-due`,
`--estimate`, `--clear-estimate`, `--spent`, `--clear-spent`, `--goal-item`,
`--no-goal-item`, `--json`.
`--desc` and `--accept` take values that start with `-`, as in `item new`.
A field and its `--clear-*` flag cannot be given in the same edit.

Pass at least one flag. Without flags the command opens `$VISUAL` / `$EDITOR`, or
else `nvim`, `vim` or `vi`; agents must never do that. What the human wrote there, or in the form
for it on the board, and has not saved yet is kept in `unsaved/` in the state directory, and their next
edit goes on from it: leave it alone. In the
template, a description or acceptance line `# Description` or `# Acceptance` is shown with a
leading `\`, and a line starting with `\` gets another one; saving restores the text as it was.

Only the fields that the flags name are written, and the editor only saves those that the human has
changed there. So you can edit an item while the human has it open. If both of you have changed the
same field, yours stays until the human decides.

The `edited` event names the changed fields in its `note`: `changed: points, acceptance`, or
`changed by an agent: acceptance` if the command ran in the pane of an agent that works for a board.
`fields updated` is an edit that has changed nothing, or an old one. If the description or the
acceptance criteria have changed, the event in `item show --json` also has
`"edit": {"before": {"acceptance": "..."}, "by_human": false}`, with the text from before or `null`
if there was none.

### `item start`

In `worktree` mode the worktree is prepared before the agent starts: the files
named in the main checkout's `.worktreeinclude` that Git ignores are copied
without overwriting anything, then `[worktree] setup` runs. Each step is printed
to stderr. If one fails or exceeds `setup_timeout_secs`, no agent starts, the
command exits with the end of the output, and the item stays in Ready with a
`preparation_failed` event (`item show --json` → `.events`). Fix the cause and
start again; every start repeats the preparation. `--dry-run` runs nothing and
reports the command as `.setup`.

In `worktree` mode no agent works in a checkout that somebody else has made. `item start`,
`item rework` with a new agent, `item review start` and `item check` fail with `<key>: its branch
... is checked out in ..., which the board has not created and does not work in`, and nothing
changes there. The message has the command that gets the branch back into the item's worktree. It
leaves the files of that checkout alone, but takes its branch away, so run it only when the user
agrees. Only `item check` and `item review start` do look at such a checkout, as long as the board
has not started the item: somebody works on it there by hand.

If the new agent has a question of its own before it takes any work, such as whether
to trust the repository, it gets no brief. The command fails with `... is Waiting for
Approval in <repository>; answer it ..., then start the item again`, the agent's tab
stays open, and the item stays in Ready. Only the human answers such a question: relay
the message, and never confirm it for them, for example with `herdr agent send-keys`.
Afterwards the same command starts the item and closes that tab. `item review start`,
`item rework` and `item move <key> done` with a finalizer behave alike and leave the
item in Review. The history keeps the reason, here and when an agent does not start for
another reason: as `start_failed` for `item start` and `item rework`, and as
`review_cancelled` or `finalize_cancelled` otherwise.

One worktree of a repository is created at a time. A start waits for the others, for ten
minutes at most, and fails with `another worktree of ... is still being created` after that.

If somebody has already done a part of the item, the new agent goes on with it: with the
commits on its branch that the base branch lacks, and with changes that are not committed, in
its worktree or at `refs/scrum/saved/s-12`. Its brief says where that was done and where to
look. `earlier_work` in the JSON says what it goes on with, and is `null` otherwise. Such an
item starts in a worktree in every `workspace_mode`. If the worktree has other changes than the
saved ones, it stays as it is, and `warning` names the reference of the others.

#### Start queue

`item start <key>... --queue` starts what can start now and queues the rest. A queued item
starts by itself once all its dependencies are Done and fewer items are at work on this
computer than [`[wip_limits] in_progress`](#capacity-and-wip-warnings) allows: In Progress,
plus those whose agent the queue is starting. Without that limit only the dependencies count.
The first in the queue starts first, but one that waits for a dependency lets later ones pass.
Nothing starts that a human has not queued.

On a board without `[finalize] agent`, a dependency that is Done may not be merged yet. Then the
item waits until every commit of that branch is in the Base Branch it would start from: `S-2:
queued to start · waits for the merge of scrum/demo/s-1 (S-1) into main`. The next sync after the
merge starts it. Git cannot tell a squash or a cherry-pick from a missing merge; after one, a plain
`item start S-2` starts the item, or deleting the branch of S-1 frees everything that waits for it.
Both, like the merge itself, are up to the user. A plain `item start` does not wait for a merge: it
starts and has a `warning` that names the branches.

- Every key has to be Ready and not queued already, or nothing happens. `--queue` and
  `--force` exclude each other. `--agent` and `--agent-arg` are kept for the start. Without
  `--agent-arg`, the [arguments in the configuration](#configuration-relevant-to-agents) are read
  when the agent starts, by the difficulty that the item has then.
- Items of [other machines](#start-on-another-machine) can be queued as well, and `--on NAME`
  assigns all of them to that machine first. They count for the limit of their machine, which
  `[wip_limits.machines]` can set, from the moment they are dispatched, and wait while it is
  offline. A machine that is full or offline does not hold up items for others. The machine must
  have joined the board, or nothing is queued. The queue never changes the machine of an item,
  and only [chooses one](#the-queue-chooses-the-machine) for items that have none.
- It prints `<key>: queued to start · waits for S-1` (or `· waits for room, 2 ahead`, `· next
  once In Progress has room`) for what waits; for another machine `queued to start on mini ·
  waits for S-1` (or `· waits until it is online`, `· waits for room there, 2 ahead`, `· next once
  it has room`). With `--json`, an item that started has the object of a plain start, one that
  was dispatched that of [`--on`](#start-on-another-machine), and one that waits is `{"key",
  "queued_start"}`; several keys give an array in the order of the command. The command waits for the starts that begin at once
  and exits with an error if one of them fails.
- `queued_start` in `item show --json`, and of every item in `item list --json` and
  `sprint current --json`, is `null` or has `agent`, `agent_args`, `herdr_socket`,
  `queued_at`, `starting_since` (`null` until its agent is being started), `waits_for` (keys
  that are not Done) and `ahead` (the items before it that could take the next place, for
  another machine those of the same one). `waits_for_merge` is only there while dependencies are Done
  but not merged, with `item`, `branch` and `base_branch` of each. For another machine it also has `machine` and
  `waits_until_online`, and `waits_until_back` while the user has [sent that machine
  away](#machines). `awaits_work_from` is there for up to two minutes after an item was handed
  over, and names the machine whose last work is still to come. Once dispatched, the item has
  `dispatch` instead.
- With `--dry-run` nothing is started or queued.
- `item unqueue` leaves the item in Ready and assigned, also if it was dispatched and its agent
  is not at work yet; `--json` prints `[{"key", "was_starting"}]`. The
  item also leaves the queue when it leaves Ready, is archived, or is started without
  `--queue`.
- A start that fails is not tried again: the item stays in Ready, leaves the queue and waits
  for the human. That is also so if an item it waits for is cancelled, archived or
  transferred, or if its machine is revoked, leaves the board or gets [no new
  items](#machines) any more.
- The history has `start_queued`, then `started`, `start_unqueued` or
  `queued_start_failed` with the reason; for another machine `dispatched`, `started` and
  `dispatch_failed`. A command that makes room prints `<key>: its turn to
  be started; starting it from tab ...`, with `--json` on stderr. Do not wait for it and do
  not start the item yourself.

#### The queue chooses the machine

With `item start <key>... --queue`, the queue chooses the machine of items that have none, if the
board is shared and the `config.toml` of the main machine has a `priority` for at least one machine
in [`[machines.NAME]`](#machines), or `assign = false` for this computer. With only a
`max_difficulty` for this computer, it chooses for the items that are harder, and the others start
here. `--anywhere` has it choose without these settings, and first cancels the assignment of items
that have one; it needs `--queue` and excludes `--on`. In all other cases items without a machine
start on this computer.

- The queue chooses once every dependency is Done, among the machines that have joined the board,
  are online, have room (`[wip_limits]`), do not have `assign = false` and [take items of this
  difficulty](#machines). The lowest `priority` comes first (3 if it is not set), then the fewest
  items at work, then this computer, then the name. If there is none, the item waits for the first
  one that fits.
- An item of another machine is assigned to it from then on; one that starts on this computer has
  its name as `machine` once its agent has started. Nothing changes the machine later, and a start
  that fails is not tried on another one.
- To have an item done on a certain machine, use `--on NAME`, for this computer with its own name.
- `queued_start` has `machine_choice` for such an item: `now` is the machine that it would be at
  the moment or `null`, and `waits_for` is `room`, `online` (none of them is online), `machine`
  (none that has joined takes it) or `null`. An item that has just started or was dispatched
  has `machine_choice` with the chosen one in `now`. Both are missing for all other items. `ahead`
  counts only items that the queue chooses for as well.
- The text says so after what the item waits for: `S-2: queued to start · waits for S-1 · chosen
  by the queue, now mini`. Other states are `goes to mini next`, `next once a machine has room`,
  `waits until a machine has room, 2 ahead`, `waits until a machine is online` and `no machine
  takes it`. `item show` has `machine: chosen by the queue, now mini`. With `--dry-run`, it
  says what would be chosen now.
- It is refused if no machine that has joined the board gets new items: `S-1 cannot be queued: no
  machine gets new items that has joined the board`. So is an item that is too hard for all of
  them: `S-1 cannot be queued: it is hard, and no machine of the board takes such items`; one that
  waits already leaves the queue then, and it is the user's turn. `--anywhere` is also refused
  without a [hub](#hub) and on a board that is not shared.
- The note of `start_queued` is `for a machine that the queue chooses`, unless the item waits for
  others, which it names then. The choice is recorded
  as `machine_changed` with the note `the start queue chose mini`, also for this computer.
- An item that waits already keeps to what was decided when it was queued, whatever `priority` or
  `assign` say since. Its difficulty and the `max_difficulty` of this computer count as they are now:
  once it is too hard for this computer, the queue chooses another machine for it.

#### Start on another machine

`item start <key>... --on NAME` assigns the items to that [machine](#machines) and starts their
agents there. Without `--on`, each item starts on the machine that it is assigned to. It runs on
the main machine of a [shared board](#hub) that the other one has joined.

- The other machine gets the text of the item, the commit of the base branch here with the
  commits that it lacks, and the Definition of Done, `setup` and language of this computer.
- What somebody has already done on the item goes along as well, with the changes that are not
  committed. The worktree here stays as it is; its changes are also kept at
  `refs/scrum/outgoing/s-12`. What only the other machine has of the item is kept there, at
  `refs/scrum/kept/s-12-...`, and its history there says so (`own_work_kept`).
- The conditions are those of a start here. It is also refused if the machine is offline, has not
  joined the board, gets [no new items](#machines) or only easier ones, or if the item is on its
  way already (`S-1 has been dispatched to mini; take it back first`). Nothing is started then.
  With [`--queue`](#start-queue) an offline machine is no obstacle: the item waits. `--agent-arg`
  is only for this computer.
- The command does not wait for the agent. It prints `dispatched S-1 to mini; ...`, and with
  `--json` an object with `key`, `machine`, `dispatch`, `agent`, `branch`, `base_branch`,
  `base_commit`, `setup`, `dry_run`, `earlier_work` and `warning`.
- The item stays Ready until its agent is at work. Meanwhile `dispatch` in `item show --json` has
  `id`, `machine`, `base`, `dispatched_at`, `started_at` (`null` until then) and
  `reported_at`; `item list --json` has the same for such items only. `item move KEY in-progress`
  fails.
- If nobody there picks it up within two minutes, or the agent cannot start, the item stays
  Ready with a `dispatch_failed` event whose note says why, and waits for the human. Nothing is
  tried again.
- A machine with an older herdr-scrum cannot go on with earlier work. Its `dispatch_failed` says
  `mini does not understand it; update herdr-scrum there`: tell the user.
- Events: `dispatched` (`to mini from main at 1f0c5b0`, and `, with the earlier work up to
  9b2d7f3` if there is any), then `started` (`scrum-shop-s-12 on
  mini`) or `dispatch_failed`.
- `--dry-run` says what would be sent, and does not ask the hub.

### `item rework`

`item rework` returns an item from `Review` to `In Progress`, gives the reason to
the Developer Agent and records it. `--from-file -` reads stdin; passing both a
reason and `--from-file`, or neither, is an error.

- Linked agent still running: it gets the reason as a message.
- Linked agent gone, or none linked: a new agent starts where the work is, in
  `worktree` mode in the item's worktree, whose preparation runs again. Its brief
  lists every reason so far. `--agent` and `--agent-arg` apply only here.
- Linked agent Waiting for Approval: the command fails and names the agent. A
  human has to answer it (`herdr agent focus <agent>`) before the item can be
  returned.
- It also fails, and the item stays in Review, if the item is not in Review, has a
  pending review or finalize (see [Agent review](#agent-review) and
  [Done finalize gate](#done-finalize-gate) for the exceptions), has
  open dependencies (`--force` skips this), or if
  the reason cannot be delivered or the new agent does not start.

The event is `rework_requested`, with the whole reason as its note.
Automatic Review records `auto_rework_requested` instead. The event's `payload_json` records
how it came about: `kind` is `review` (with the Reviewer agent's `agent_kind`), `checks`,
`merge` or `human`, and for Automatic Review `commit` is there when it was known. A record
from an older version has no kind. The JSON result:

```json
{
  "item": { "key": "S-12", "status": "in_progress" },
  "agent": "scrum-demo-s-12",
  "machine": null,
  "started": null,
  "warnings": []
}
```

`item` is complete, as in `item show`. `started` is the result of `item start`
when a new agent was needed. Warnings, such as an exceeded WIP limit, also go to
stderr.

`item show` has the latest return since the item was last accepted (until it is Done). In the
text it is a `rework:` line with the kind, who returned it, the local time, which return it
was and the whole reason indented below; with `--json`, `rework` is `{ "at", "by", "kind",
"reason", "count" }` or `null`. `kind` is `review`, `checks`, `merge`, `human` or `null` for
an old record; `by` is the Reviewer agent's kind (`reviewer` if it is not known), `checks`,
`finalizer`, `human` or `automatic_review` for an old record; `at` is the time of the record
in RFC 3339; `reason` is its full note; and `count` is how many returns there were since the
item was last accepted. Moving an item back to In Progress with `item move` is not a Rework.
Another machine shows the same return from the copy of the board, and an item that is at
another machine has the return recorded there as well.

If the item is at another [machine](#machines) (`dispatch` in `item show --json`), whoever
returns it, that machine goes on with it:

- `machine` is its name, and `started` is `null`. The command prints `S-12 is In Progress again;
  mini gets the reason and goes on with it` and does not wait. If the machine is offline, a
  warning says so. `--agent` and `--agent-arg` have no effect.
- While the user has [sent that machine away](#machines), another one goes on instead: the item is
  Ready and first in the start queue, `handed_over_from` names the machine that had it, and
  `machine` and `started` are `null`.
- There, the linked agent gets the reason, or a new one starts in the same worktree. The latter
  is a `started` event (`scrum-demo-s-12 on mini`) on the main machine.
- The branch there first gets what the main machine has added to it. If the agent has work that
  is not committed or reported, it is told to merge that from `refs/scrum/incoming/s-12`.
- If no agent goes on, the item is in Review again, with a `dispatch_failed` event whose note
  says why, and waits for the human. Nothing is tried again.

### `item prompt`

`item prompt` sends a message to the agent already linked to an item and
records a `prompted` event (note: a 200-character preview). `--from-file -`
reads stdin; passing both a message and `--from-file` is an error.

- The item must have an `agent_name`; otherwise the command fails and writes
  nothing. Run `item start` or `item link --agent` first.
- It also fails if the agent is in another Herdr session, and names that session. If that
  session has ended, it names the commands that bring the item a new agent in this one,
  depending on the status: `item rework` in Review, otherwise `item start` once the item is
  Ready again.
- `agent_blocked` and `agent_prompt_stalled` are returned as errors and are
  **not** retried. Inspect the pane before sending again.
- `--capture` (optional line count, default 40) also records the agent's
  recent terminal output as an `agent_output` event, capped at 2 KB. The JSON
  result includes `captured` and `capture_error`; a capture failure is a
  warning, not a prompt failure.
- Intended for the human. An agent should only prompt another agent when the
  user explicitly asks it to.

#### Agents on another machine

If the item is dispatched to another machine and its agent has started there, `item prompt` on
the main machine sends the message there: `sent to mini, where the agent of S-1 works`. If that
machine is offline, it says for how long; the message arrives once it is back.

- Exit status 0 means that the message is on its way, not that the agent has it. Do not send it
  again because nothing seems to happen: it is delivered once, in the order of sending.
- If the agent cannot get it, because it waits for an approval, has exited or its Herdr session
  is not open, the item gets a `prompt_not_delivered` event some time later. Its note has the
  reason and how the text begins: `not delivered by mini, the agent has exited: commit first`.
  `maybe not delivered` means that the agent may have it after all. Nothing is sent again by
  itself; leave that to the user.
- `--json` has `key`, `agent`, `machine`, `online` (`null` if this computer has not heard from
  the hub lately), `chars`, `preview` and `event`.
- `--capture` only gives a warning, because the output stays on the other machine.
- It fails and sends nothing if the agent has not started there yet (`S-1 has been dispatched to
  mini, where its agent has not started yet`) or the dispatch is over (`S-1 is not worked on at
  mini any more: its dispatch is over`).

### `item focus`

`item focus` moves the user's Herdr focus to the Finalizer while a finalize is
pending, to the Reviewer while a review is pending, and otherwise to the
Developer Agent. An agent that has a question at its start (see
[`item start`](#item-start)) comes first. If the agent is not running, it tries the
agent's tab, then its workspace, then the item's worktree, whose workspace it reopens
if needed.

- `--json` returns `key`, `place` (`agent`, `tab`, `workspace`, `worktree` or `machine`)
  and `target` (the agent name, the Herdr id, the worktree path or the name of the machine).
- With nowhere to go it exits with status 1 and says why: the item has not been
  started, its worktree is gone after the merge, everything is closed, or it is worked on
  in another Herdr session. If that session has ended, only the item's worktree is left to
  go to.
- If the agent works on another machine, it asks that one through the hub to show the agent in its
  Herdr. It prints `asking mini to show the agent of S-1…` to stderr and waits for the answer, 40
  seconds at most. With `place` `machine`, the user still has to select that machine in Herdr's
  sidebar.
- If that machine is offline, too old, has no open Herdr session or does not answer in time, or
  the agent has exited, it exits with status 1 and says on which machine the agent is and why.
  Nothing moves there later; only after `no answer came` it may have moved already.
- On a joined board, it follows an item dispatched to this computer to its agent here, or to
  its tab, workspace or worktree. For every other item, including one in review or merge, it asks
  the main machine, never using the Herdr ids recorded in the copy.
- It changes nothing on the board.
- An id that starts with `gone:`, such as `"pane_id": "gone:w5:p1"` in `item show --json`, counts
  as closed: Herdr has started again and may have given that id to somebody else. Never take the
  `gone:` off to use it. `item rework` or `item start` brings the item a new agent.

### Cross-board transfer

`item transfer S-1 --to-board other --copy` creates a copy in the target
board's product backlog; without `--copy` the source is archived instead
(history stays) and records `moved_to_board`. Copied fields: kind, title,
description, acceptance, priority, points, difficulty, labels, external ref, due date,
estimate, time spent and machine. Links, events, dependencies, hierarchy and sprint
membership are not copied. The target board must exist and must not be
archived; same-board transfers are rejected.

### Due dates and time tracking

- `--due YYYY-MM-DD` is validated by the CLI and store; invalid dates are
  rejected before anything is written. A date is always saved and shown as
  `YYYY-MM-DD`, however it was entered.
- `--estimate` and `--spent` are minutes. Either can be set independently.
- `item show --json` includes `due_on`, `estimate_minutes` and
  `spent_minutes`; the text output and TUI details display them.
- `item list --overdue` returns items whose `due_on` is before today.
  Done/Cancelled items are not marked overdue in the TUI.
- Clearing uses `--clear-due`, `--clear-estimate`, `--clear-spent`.

### Machines

An item can be assigned to one of the user's machines, and starts [on that
machine](#start-on-another-machine).

- `item new ... --machine mini` and `item edit KEY --machine mini` assign it, and
  `item edit KEY --clear-machine` cancels that. A name has 1 to 32 lowercase letters, digits
  or hyphens; any other is refused.
- `[machines.NAME] alias = "M6 主机"` changes only how the board and notifications show the
  machine; `hub status` writes `NAME (alias)`. Commands, `--machine`, settings keys, `machine`
  in JSON, history and briefs keep `NAME` and accept no alias. When the user names a machine by
  its alias, use its real `name` in commands. Set it on the main machine of a shared board only:
  the other computers show what is set there, whatever their own `config.toml` says.
- `[machines.NAME] color = "violet"` changes only the colour of the machine on the board: `cyan`,
  `sky`, `blue`, `violet`, `lavender`, `pink`, `teal`, `mint`, `indigo`, `purple`, `magenta`, `rose`,
  `coral`, `orange`, `brown`, `silver` or `"#rrggbb"`, in any case; anything else makes the whole
  `config.toml` invalid. Without it the board gives the machine one of the first six. Like `alias`,
  set it on the main machine only. [`hub machine`](#hub-machine) shows and sets both.
- `machine` is the name or `null`, in `item show --json`, `item list --json` and
  `sprint current --json`. The table of `item list` has the column `MACHINE` only if one of
  the listed items has a machine.
- On a shared board, an item without a machine gets the name of the main machine when it goes to In
  Progress there, by `item start`, `item start --queue`, `item move` or anything else, and keeps it in
  Review and Done. The event is `machine_changed` with the note `started on mac`: no human has
  assigned it. Back in Ready, it starts on that machine again, unless `--clear-machine` or
  `--anywhere` cancels that. If its agent does not start, `machine` stays `null`, as it does without
  a hub and on a board that is not shared. If the queue chose this computer for that very start, its
  note is the only one; after a choice whose agent did not start, the next start adds `started on
  mac`.
- An item of another machine never starts here, also not with `--force`. Without a hub or on a
  board that is not shared, `item start` fails: `S-1 is assigned to the machine mini, so it
  cannot be started here`. The same goes for the [start queue](#start-queue). An item
  that is in the start queue or linked to an agent here cannot be assigned to another machine,
  and one that is queued for another machine keeps it until `item unqueue`.
- If this computer is connected to a [hub](#hub), only the machines there are accepted, also
  in a plan: `no machine named new is registered with the hub; there are: mac, mini`. Items
  of this computer can be started here. An item with a name that is not registered keeps it;
  the text of `item list` and `item show` says `(not registered)`, the JSON does not.
- `[machines.NAME] assign = false` in the `config.toml` of the main machine keeps new items away
  from a machine. No item can be assigned to it, also not in a plan, or started on it, also not
  with `--force`; for the name of this computer that includes items without a machine, unless
  they are queued and [the queue chooses](#the-queue-chooses-the-machine) another one. The
  refusal says `mini gets no new items` and names the setting. What was assigned to it stays so,
  what waits for it leaves the [start queue](#start-queue), and what is at work there goes on,
  also with a Rework. Only the user changes this setting: tell them, or propose another machine.
- `[machines.NAME] max_difficulty`, `easy`, `medium` or `hard`, is the hardest difficulty that a
  machine takes; without it, it takes all. An item without a difficulty counts as medium. A harder
  item cannot be assigned to it, also not in a plan, or started on it, also not with `--force`:
  `S-1 is hard, and mini only takes items up to medium`. For the name of this computer that includes
  items without a machine, unless they are queued and [the queue
  chooses](#the-queue-chooses-the-machine) another one that takes them. An item that is assigned to
  it, waits and is too hard by now leaves the [start queue](#start-queue), and what is at work there
  goes on, also with a Rework. Do not lower the difficulty of an item to get around this: propose
  another machine, or ask the user.
- `item edit`, `item refine` and `plan` save a difficulty that is too hard for the machine of the
  item, and warn as long as nobody has started it: `S-1 is hard now, and mini only takes items up to
  medium: ...; it cannot be started there unless you change its difficulty or this setting, or assign
  it to another machine`. `item edit` and `item refine` warn on stderr; `plan` warns in its
  `--dry-run` preview, on stderr when applied, and in `warnings` with `--json`. Tell the user.
- `[machines.NAME] priority`, from 1 (first) to 5, says which machine [the queue
  chooses](#the-queue-chooses-the-machine) first. This is also up to the user.
- `hub away NAME` says that a machine is gone for a while. It gets no new items, also not from the
  queue: `mini has been away for 5m and gets no new items`. What is In Progress, Blocked or about
  to start there is taken back, goes first in the [start queue](#start-queue), and another machine
  goes on with it, or this computer. The command lists these items on stderr and asks; without a
  terminal it needs `--yes`. An item in Review stays, and another machine does its Rework. An item
  in the queue that is assigned to the machine waits until it is back. `--keep` leaves everything
  there and only stops new items. An item that no other machine takes, mostly because of its
  difficulty, stays as well, and is finished there. `--json` returns `machine`, `away` (`since`,
  `keep`), `handed_over`, `staying`, `in_review` and `waiting_for_it` (keys, with the board if
  several are shared). `hub back NAME` ends it; its JSON has `machine` and `was_away`. With a
  name, both are only for the main machine. A computer that shares no board refuses them.
- `hub away` without a name, on a computer that has joined the board of another one, says that this
  computer leaves. It tells the main machines, waits for two minutes at most until they have taken
  the items back and the hub has the last of the work, and only then says that the computer `can be
  disconnected now`. `--keep` and `--yes` mean the same. If any item still needs this computer, it
  fails after it has sent the newest state, and says why and what disconnecting comes to. `--json`
  returns `machine`, `main_machines`, `can_disconnect`, `handed_over`, `not_ready`, `kept`,
  `in_review` and `not_told` (main machines that hear of it only once the hub can be reached), also
  when it fails. Each in `not_ready` has `item`, `main_machine`, `message`, `taken_back`,
  `saved_as_of` and `reason`: `main_machine_offline`, `main_machine_too_old`, `timeout` (also if no
  other machine takes the item), `hub_unreachable`, `agent_not_stopped` or `not_sent`. `hub back`
  without a name ends it; its JSON has `machine`, `told` and `not_told`. `said_away_at` in `hub
  status --json` is since when this computer is away by its own word. On a computer that is only a
  main machine both are refused, because its boards stand still without it.
- `[machines.NAME] hand_over_after_mins` does the same by itself once the machine has been offline
  for that long, but only for items for which the queue chose it, and that another machine takes.
  Without it, items wait for their machine. Both are up to the user. The events are `taken_back` and, once the item goes on,
  `handed_over`: `from mini to air, with the work as of 2026-12-29 14:05`.
- `[machines.NAME] may_change = true` lets a machine ask this computer to change its boards, such as
  to accept an item. It is off for every machine, and only the user switches it on: never propose it
  to get around a refusal, and never write it yourself. No command sends such a request. An event
  that came of one has `from_machine` in `item show --json`, the real name of that machine, and its
  line in `item show` ends with `, from mini`; the field is missing for everything that was done on
  this computer. `change_failed` says why nothing came of a request after all, for example because a
  check has failed: the item is still where it was. An item that was moved to Review `from mini` is
  not reviewed by itself, also with `[review] auto`, because no request starts a Reviewer. See
  [Which machines may change a
  board](https://github.com/maybewaityou/herdr-scrum/blob/main/docs/machines.md#which-machines-may-change-a-board).
- Events are recorded as `machine_changed`, with a note such as `assigned to mini`,
  `reassigned from mini to studio` or `no longer assigned to studio`.
- `item take-back KEY...` takes items back from the machine that works on them, whether or not
  it is online: `S-1 is taken back from mini`. They are Ready and not assigned then, with the
  event `taken_back`. That machine stops its agent once it hears of it, and keeps its worktree
  and its branch, which the output names. Only the user decides this. With
  `--json` it returns the item, or a list for several. If one of them is not at another machine
  (`S-1 is not at another machine`), or is being reviewed or merged, none is taken back.
- `saved_progress` in `item show --json` says how far the work at another machine is saved here,
  which is updated every few minutes. It is `null` or
  `{"dispatch", "machine", "at", "commit", "changes", "changes_left_out", "last"}`: `at` is when
  it was like this, `commit` the last commit there, and `changes` a commit on top of it with what
  was not committed, or `null`. `changes_left_out` is `true` if that was too large and is only on
  the other machine. `refs/scrum/saved/s-1` is at `changes`, or else at `commit`. It is also
  `null` on the copy of the board of another machine.
- When an item is taken back, `commit` goes on its branch here, unless that has other commits. A
  machine that is online sends its last state after that (`last` is `true`), which nothing waits
  for but an item that is handed over. The event `progress_saved` says each time what became of it. The next agent goes on with
  the branch and with `changes`, wherever the item is started. Once somebody has started the
  item again, or it is reported, Done or cancelled, `saved_progress` is `null`.
- Until then `S-1 has been dispatched to mini; take it back first` refuses to assign or archive
  the item, to move it to another board, or to Ready or Backlog. `sprint close` and `sprint
  cancel` take back what is not finished.
- `boards unshare`, `hub revoke`, `hub disconnect` and, on the other machine, `boards leave` fail
  as well while items are at another machine. They name the items and the commands that take them
  back. `hub disconnect --force` on the other machine stops the agents of these items, keeps their
  branches and cleans up items that are Done or cancelled there as far as it can; it is for when
  the main machine or the hub is gone for good.
- `boards leave` and `hub disconnect` on the other machine first stop agents that are still at work
  on items that were taken back, and clean up items that are Done or cancelled at their main
  machines as the background step would: stop the agent, remove the worktree and delete the
  branch, keeping what only this computer has and naming it. If Herdr does not answer or cannot
  close a pane, or another `hub clean-up` is still cleaning up after such an item, they fail with
  `the agents of these items could not be stopped` (or say that another `hub clean-up` is still
  cleaning up) and name each item with the reason. The connection, the board and all items are as
  before then: run them again once Herdr answers or the cleanup has finished. `--force` disconnects
  all the same, cleans up what it can, and prints a warning for each agent that may still be at
  work and for what stays here; report these to the user. For `boards leave`, only the items of
  that board count. If they fail with `still exchanging data with the hub`, run them again in a
  moment.
- Backups, `restore` and `item transfer` keep the assignment. Only a copy (`--copy`) is not
  assigned to a machine that does not take it, because of `assign` or `max_difficulty`; the output
  has a warning then. A machine that the item only has because it was started there (`started on
  mac`) does not go along to another board. An unfinished item also loses it when the main machine
  runs `hub disconnect`, and by a `restore` on a computer with another name: it can go on there.
  `item edit KEY --machine mac` assigns it to that same machine: the history then says `assigned to
  mac`, and it keeps the machine like any other assigned item.

### Parent / subtask hierarchy

Any item can be the parent of another; no new `kind` is introduced.

- `item new ... --parent S-3` and `item edit KEY --parent S-3` link an item.
  `item edit KEY --clear-parent` removes the link.
- Self-parenting and cycles are rejected (`ParentSelf` / `ParentCycle`).
- `item show --json` includes
  `"hierarchy": {"parent": "S-3", "children": ["S-7"]}`. Children are
  non-archived and ordered by priority, rank, id.
- Events are recorded as `parent_changed` on the child.
- Backups carry `parent_id`; restore remaps the old ids to the restored board
  and validates the hierarchy for cycles.

### Steps

`item steps <key> 2/5` says that the work on an item is divided into five steps and two of them
are done. It is what the agent itself says, neither points nor acceptance criteria.

- Only for an item In Progress; for any other the error names its status. The total is 1 to 99,
  and no more steps can be done than there are. A refused report leaves the last one as it was.
- If the item is Blocked only because its own agent had to get approval for the command, that
  agent's report counts, and the item goes back to In Progress. A block that was declared with
  `item block` stays.
- The total may change later, and fewer steps may be done than before.
- `item start`, `item rework`, reopening and going back to Ready or Backlog clear the steps;
  a block does not.
- `item show --json` has `"steps": {"done": 2, "total": 5}`, and so does every item in
  `item list --json` and `sprint current --json`. Without a report there is no such field.
  `item steps --json` prints `{"key": "S-1", "steps": {"done": 2, "total": 5}}`.
- Reports are not in the history, and backups leave the steps out.
- The brief of `item start` and the message of `item rework` have the full command.
- For an item that another [machine](#machines) has dispatched to this computer, that machine gets
  the last report within seconds and shows it like one of its own. Report it here all the same.

### Review stages

For an item in Review, `item show` says how many of the stages up to Done it is through with, and
which one is next: `stage: 1/3 · next: review`. Nobody reports them; the board sees them itself.

- `item show --json` has `"stages": {"done": 1, "total": 3, "next": "review"}`. `next` is `checks`,
  `review` or `acceptance`, which includes the merge. Outside of Review there is no such field, and
  `item list --json` and `sprint current --json` never have it.
- `total` only counts the stages that the board has: the checks if the Definition of Done has an
  entry with a `check` and `enforce` is not `off`, the review if Automatic Review is on or somebody
  has started one, and always the acceptance.
- Checks and a review count for the commit that they passed with. After a new commit they are open
  again, and a Rework begins all of them anew. A stage that has failed is not done.
- On the board of another [machine](#machines), whose settings and commits are not known here, the
  checks and the review count once they have begun there, and new commits undo nothing.

### Completion Report

`item move <key> review --summary TEXT` moves an item to Review and records the
summary as a `completion_reported` event. `--summary-file FILE` reads it from a
file, `-` from stdin; the two flags exclude each other.

- Only for one item and only with `review`; an empty summary is an error.
- An item that is already in Review gets the new report without a move.
- `item show --json` returns `completion_report`:
  `{"state": "reported", "at": "...", "summary": "..."}`, or
  `{"state": "missing"}` when the item is in Review only because its agent stopped
  or exited, or `null`.
- Only a report since the item last entered In Progress counts. Older ones are
  still in `events`.
- The review brief contains the current report, with a `>` in front of each line, or says that
  there is none.

### Reports from other machines

An item that the board's main machine has dispatched to another [machine](#machines) is
reported there with the same command, and reviewed and merged on the main machine.

On the machine that works on it:

- `item move <key> review` needs `--summary` or `--summary-file`, and the worktree of the item
  must have no uncommitted changes. All its commits together can have up to 64 MB.
- The summary, the commits, the last results of `item check` for the last commit and the
  follow-ups are saved as one message and sent as soon as the [hub](#hub) answers. The
  follow-ups are only listed on the main machine.
- After another commit, the same command reports again. It fails if the main machine does not
  wait for this item any more.

On the main machine:

- The report is taken in by itself, in a Herdr tab: the commits go to the item's branch, its
  worktree is prepared, and the item moves to Review. It has a worktree and is merged whatever
  the `workspace_mode` of the board is.
- Until then, `arrived_report` in `item show --json` is `{"machine", "sent_at", "problem"}`,
  otherwise `null`. `problem` is `null`, or says why the last attempt has failed. It is
  repeated by itself; `item take-in <key>` does so at once, and exits with an error if it fails
  again.
- If the worktree cannot be prepared, the item is in Review and Automatic Review has stopped.
  Once the cause is corrected, `item take-in <key>` prepares it again and goes on.
- `item check <key>` fails until the report is in: `<key> is being worked on at mini, so its
  checks run there`. Afterwards, `dod.entries[].check_machine` names the machine on which a
  check ran, and is missing if that was this computer. What has passed there on the commit is not run
  again. `check_failure` of a check that failed there has the `machine` as well, and
  `exit_code` is `null`.
- After a failed merge, the agent there gets the Rework once the newest Base Branch commits are
  there. If they do not get there after a second attempt, the item is in Review again and the
  event `dispatch_failed` says why; it does not begin later by itself, so it has to be returned
  once more.
- After a Rework, the branch goes to the commits of the new report, also if the agent has
  rewritten the earlier ones. While the worktree has uncommitted changes, `problem` says so and
  nothing moves.
- Once the item is Done or cancelled, the other machine ends the agent and removes its worktree
  and branch there. What is not committed or was not reported stays; the note of the last `moved`
  event there says so.
- A report that comes after the item was taken back or dispatched again changes nothing, nor
  does one whose commits are damaged. The event `report_not_used` says so, and for a late one
  under which `refs/scrum/incoming/...` its commits are.

### Follow-ups

A follow-up is something that is worth handling later but does not stand in the way of
accepting the item it was found on. Agents leave them; the human decides about them.

| Command | Purpose |
|---|---|
| `follow-up list [--all] [--item KEY] [--json]` | The open follow-ups of the board or of one item, oldest first; `--all` includes those that are dealt with (read-only) |
| `follow-up file <id> [--json]` | **Human-only**: put one into the Product Backlog as an item of its own |
| `follow-up dismiss <id> [--json]` | **Human-only**: mark one as not to be done |

- `--follow-up TEXT` (repeatable) goes with a Completion Report
  (`item move <key> review --summary ...`) or with
  `item review finish --verdict approved`. Without a report, or with a rejection, the
  command fails and records nothing. `TEXT` may start with `-`.
- An empty text is ignored, and so is one that the item has already, whatever became of it.
- `file` returns the new item: a `task` with priority 3 and the label `follow-up`, in the
  Product Backlog without a sprint. Its title is the first line of the text, and its
  description says where it is from. It works once; then the command fails and names the
  item. One that was dismissed can still be filed.
- The JSON of a follow-up, in `follow-up list` and `follow-up dismiss`:

  ```json
  {
    "id": 3,
    "item": "S-12",
    "item_title": "Retry uploads",
    "text": "Uploads above 1 GB are slow",
    "source": "reviewer",
    "agent": "review-demo-s-12",
    "created_at": "2026-12-27T10:00:00Z",
    "state": "filed",
    "filed_as": "S-80",
    "settled_at": "2026-12-28T09:00:00Z"
  }
  ```

  `source` is `developer` or `reviewer`, and `state` is `open`, `filed` or `dismissed`.
  `agent` is `null` if the report did not come from the item's own agent.
- `item show --json` has those of the item in `follow_ups`, and in `follow_up_of` the one
  that the item was made of, or `null`. `item review finish --json` has `follow_ups` too.
- `sprint review --json` has those of the sprint's items in `follow_ups`; the document
  lists the open ones. Backups carry all of them.

### Bulk moves and ordering

- `item move --to STATUS --key S-1 --key S-2` moves all keys in one SQLite
  transaction. Duplicate keys are ignored; an illegal transition rolls the
  whole batch back. The In Progress dependency guard applies to every key
  unless `--force` is passed.
- `item rank KEY --top` puts the item first in its status + priority group.
  `item rank KEY --after OTHER` places it right after `OTHER`; both must have
  the same status and priority. Items in other groups are unaffected.
- The TUI uses `[` / `]` for the same reordering with the neighbouring item in
  the same status + priority group, but only in Backlog, and in Ready among the
  items that are not in the start queue: those whose start failed among themselves,
  and the others among themselves. The board shows the rest in its own way:
  - Ready has what waits for the human on top, because its start failed, then what is
    being started, then the start queue, then the others.
  - In Progress and Blocked have what waits for the human on top, then the others,
    each by when the item came to the column, the earliest first.
  - Review goes by what is dealt with first: being merged, waiting for the human,
    merge queue, being checked or reviewed or queued for the checks, the rest.
  - Done has the items completed last on top.

  `item list` keeps the rank order everywhere.

### Dependencies: `item depend`

`item depend S-2 --on S-1` records a static planning relationship: S-2 waits
for S-1. It is separate from the runtime `Blocked` status. A `plan` writes the
dependencies of its items in the same transaction; `item depend` is for an item that is
already on the board.

- `item move <key> in-progress` and `item start <key>` fail while any blocker that is
  not archived is not Done or Cancelled. An archived blocker no longer counts as open.
  `--force` overrides the guard; use it only when the user agrees.
  `item start <key> --queue` [waits](#start-queue) until they are Done.
- [Automatic Acceptance](#automatic-acceptance) leaves such an item to the human.
- `item list --ready` leaves out items with an open blocker.
- `item show --json` includes
  `"dependencies": {"blocked_by": ["S-1"], "blocks": ["S-7"]}`.
- Self-dependencies and cycles are rejected. Adding an edge that already exists
  is a no-op.
- Events `dependency_added` / `dependency_removed` are recorded on the blocked
  item.
- Backups include `dependencies` as blocker/blocked item keys; restores remap
  the keys to the new board.

### Archiving

`item archive` is a soft delete: the row and its event history stay in the
database, but the item disappears from `item list` (unless
`--include-archived`), the TUI, standup and exports. Archiving also releases
managed tabs/badges and clears the Herdr link. `item show`, `backup` and
`restore` still keep archived items.

`boards archive [SLUG]` sets `board.archived_at`. An archived board is skipped
when resolving a board from the current repository; reach it explicitly with
`--board <slug>` or run `boards unarchive <slug>`.

### Deleting a board

`boards delete <SLUG|ID>` deletes a board and all its data. Only the user decides
that; archiving is the way to merely hide a board.

- The board has to be named: neither the current repository nor `--board` selects it.
- It shows the board on stderr and asks for the slug. Without a terminal it fails unless
  you pass `--yes`.
- If `[backup] dir` is set, a last backup is written there first. The output has its path
  and the `restore` command for it. Otherwise the board cannot be restored: tell the user
  before you run it.
- `--with-backups` writes no backup and deletes the automatic backups of the board too.
- It also deletes what the user wrote about the board in their editor or a form and did not save.
  It lists these texts with their files on stderr, also with `--yes`. No backup has them:
  run it without `--yes` first, and tell the user if there are any.
- It fails while an item is linked to an agent, is being checked, reviewed or merged, or
  waits in the [merge queue](#merge-queue), and while one of the texts is open in an editor.
  It names them all. Report them; do not unlink items or cancel rounds to get past it.
- It also fails for a board that is shared through the [hub](#hub), until `boards unshare`
  has ended that, which is for the user to decide as well. The same goes for `boards leave`
  where a board of another machine is shown.
- It fails if `config.toml` cannot be read.
- The repository with its branches and worktrees stays. The next command there that needs
  a board creates a new one.
- `--json` returns `board`, `items` and `sprints` (how many there were), `backup` (its
  path or `null`), `deleted_backups` (paths) and `deleted_texts` (what they were about,
  such as `S-1`).

### `item list` filters

- `--status backlog|ready|in-progress|blocked|review|done|cancelled`; an item in Review whose
  agent [waits for the human](#an-agent-that-waits-in-review) is among the blocked ones
- `--sprint all|current|backlog` (default `all`: without other filters it lists every item,
  also all Done ones)
- `--ready` only Ready items that are free to be claimed: no open blockers, not in the
  [start queue](#start-queue) and not assigned to another [machine](#machines) (overrides
  `--status`, `--sprint` and `--include-archived`). With `--machine NAME`, those of that
  machine
- `--machine NAME` only items assigned to this machine
- `--include-archived` include soft-archived items (hidden by default)
- `--kind story|task|bug|infra|spike|improvement`
- `--label TEXT` (repeatable; every label must match)
- `--priority 1..5`
- `--difficulty easy|medium|hard`; `medium` includes the items without one. The table has a
  column `DIFF` if one of the listed items has a difficulty
- `--text QUERY` matches key, title, description, acceptance, external ref and
  labels
- `--limit N`
- `--overdue` only items whose due date is before today
- `--json` prints every item with its fields and [`queued_start`](#start-queue); in the table,
  the column `START` says `queued` or `starting` for items in the start queue

## Status model

```
backlog ──► ready ──► in-progress ──► review ──► done
   │          │           │  ▲          │  ▲       │
   │          │           ▼  │          ▼  │       │
   │          │        blocked ┘       blocked     │
   │          │                                     │
   └──────────┴──► cancelled ◄──────────────────────┘   (done cannot cancel)
                 │
                 └──► backlog
```

Legal transitions, exactly:

- `backlog → ready`, `backlog → cancelled`
- `ready → backlog`, `ready → in-progress`, `ready → cancelled`
- `in-progress → ready`, `in-progress → blocked`, `in-progress → review`,
  `in-progress → cancelled`
- `blocked → in-progress`, `blocked → review`, `blocked → cancelled`
- `review → in-progress`, `review → blocked`, `review → done`
- `done → in-progress`
- `cancelled → backlog`

Illegal moves fail with exit code 1 and
`transition error: cannot move an item from <from> to <to>`.

Always use `item block` / `item unblock` for the blocked state so the reason
and note are recorded as events.

`item move <key> in-progress` and `item unblock` hand the item back to its linked
agent. If that agent is Waiting for Approval, the item ends up `blocked` with
`blocked_by: "agent"`, and a warning on stderr says so. Check `status` in the
`--json` output instead of assuming `in_progress`.

### An agent that waits in Review

While the Developer Agent, the Reviewer or the Finalizer of an item in Review is Waiting for
Approval, every command says that the item is `blocked`, and it is `review` again once the agent
has an answer, has stopped or has exited:

```json
"status": "blocked",
"blocked_by": "agent",
"waiting": { "role": "reviewer", "agent": "review-demo-s-1", "since": "2026-12-31T09:12:00Z" }
```

- `role` is `developer`, `reviewer` or `finalizer`. `machine` is there too if the agent is on
  another [machine](#machines). Any other item has no `waiting`.
- Nothing about the item changes: its checks, review, acceptance and place in the merge queue
  stay, and `item review finish`, `item finalize finish` and a Completion Report work as in
  Review. So do the moves that are legal from `review`.
- `item unblock` fails and says so: only the human can answer the agent, after `item focus <key>`.
  Do not answer it for them.
- `sync` reports `Review -> Blocked (reviewer blocked)` and `Blocked -> Review (reviewer
  working)`, with `waiting` set to the role in `--json`. The events are `agent_waiting` and
  `agent_wait_over`.
- `export --format json` says `blocked` too, with `blocked_by` and `waiting`. Only a `backup` has
  the status itself, which is `review`, and no `waiting`.
- `item archive` warns that the item was `blocked`. `item refine --apply --json` has the item in
  `item` as `item show --json` does, with `status` `blocked` and `waiting`, and so do the
  `reused` items of `plan --json`. Without `--apply`, `item refine --json` only prints `key`,
  `applied` (`false`) and `refinement`, which `--from FILE` accepts as it is.

## Sprint commands

| Command | Purpose |
|---|---|
| `boards goal set TEXT \| show \| achieve [--note] \| abandon [--note]` | Product Goal of the board (one active, history kept); its text must not be blank |
| `sprint current [--json]` | Active sprint, its items, the last closed sprint, and the next planned sprint |
| `sprint start [--name N] [--days N] [--goal G] [--capacity P] [--json]` | Start a sprint |
| `sprint start --from-planned NAME [--capacity P] [--json]` | Activate a planned sprint (cannot be combined with name/days/goal) |
| `sprint schedule [--name N] [--days N] [--goal G] [--capacity P] [--json]` | Create a planned sprint without activating it |
| `sprint edit [--sprint NAME] [--name N] [--days N] [--goal G\|--clear-goal] [--capacity P\|--clear-capacity] [--json]` | Edit the active (or a named planned) sprint |
| `sprint cancel --reason TEXT [--json]` | Cancel the active sprint; unfinished items return to Backlog; no velocity |
| `sprint close [--goal-met yes\|partial\|no [--goal-note TEXT]] [--json]` | Close the sprint, record whether the Sprint Goal was met; unfinished items return to Backlog |

Starting, scheduling, editing, closing or cancelling a sprint is a human decision. Read
`sprint current` freely; run the others only when the user explicitly asks.

`sprint current --json` shapes:

```json
{
  "sprint": { "id": 1, "name": "sprint-1", "goal": "...", "starts_on": "...",
              "ends_on": "...", "state": "active", "velocity_points": null,
              "requirements_path": null, "capacity_points": null },
  "items": [ ... ],
  "last_sprint": null,
  "next_sprint": { "name": "sprint-2", "state": "planned", ... }
}
```

Every item has the same fields as in `item list --json`, with its
[`queued_start`](#start-queue).

When no sprint is active, `sprint` is `null`, `last_sprint` and `next_sprint`
may be populated, and `items` is omitted. `sprint edit` rejects closed and
cancelled sprints, saying which one it is, and duplicate names.

`sprint close --json` returns the closed sprint (including `goal_met`,
`goal_note` and the frozen `goal_progress`) plus `done_points`,
`done_count`, `carryover_count`, `carryover_keys`, and `goal_progress`.

## Plan command

`plan` is the agent-facing counterpart of the TUI sprint planner (`G`). It
validates a JSON plan with the same rules and creates the sprint and every item
in one SQLite transaction.

| Command | Purpose |
|---|---|
| `plan --from <FILE\|-> [--mode new\|append] [--doc FILE] [--name N] [--days N] [--dry-run] [--json]` | Preview or create/append a sprint from a plan |

### Plan JSON

```json
{
  "goal": "ship the feature",
  "days": 14,
  "requirements": "optional inline Markdown document",
  "items": [
    {
      "title": "Implement the API",
      "kind": "story|task|bug|infra|spike|improvement",
      "priority": 1,
      "points": 3,
      "difficulty": "easy|medium|hard",
      "labels": ["api"],
      "description": "...",
      "acceptance": "- one list item\n- per criterion",
      "existing_key": null,
      "id": null,
      "depends_on": [],
      "machine": null,
      "goal_item": true
    }
  ]
}
```

- `goal` is optional and limited to 500 characters.
- `days` is optional, 1..=31, and defaults to the board's configured sprint
  length.
- `items` is required and must contain 1..=100 entries. `title` is required.
  `kind` defaults to `task`, `priority` to 3, and points may be omitted.
- `difficulty` is optional, but give each item one. Without it, or with `null`, a new item has
  none and a reused one keeps its own; `"none"` takes that away.
- `existing_key` is optional. Set it to a backlog item key (for example
  `"S-3"`) to move that item into the sprint instead of creating a duplicate.
  Only keys from `item list --sprint backlog` are valid; an unknown key aborts
  the whole plan. Done/Cancelled items cannot be reused, and a key may appear
  once. A reused item keeps the points it has on the board; `points` in the
  plan does not change them.
- `id` is optional: a short name that only this plan knows. Another item can
  name it in `depends_on`.
- `depends_on` is optional: what the item waits for, by an `id` in the plan or
  by the key of an item on the board, for example `["csv", "S-20"]`. An item
  reused with `existing_key` can also be named by its key. A repeated `id`, an
  unknown name, a self-dependency or a cycle rejects the whole plan, and the
  error names the item. Dependencies are written with the sprint and its items
  in the same transaction, so when one fails nothing is written. A reused item
  keeps its existing dependencies and only gains new ones. A plan without these
  two fields behaves and prints as before.
- `machine` is optional and assigns the item to a [machine](#machines). Without it, a new
  item has none and a reused one keeps its own.
- `requirements` is optional; when present it is written to
  `docs/requirements/<sprint-name>.md` and the path is stored on the sprint.

### Flags

- `--from <FILE|->` is required; `-` reads the plan from stdin.
- `--doc <FILE>` reads a Markdown document and saves it to
  `docs/requirements/<sprint-name>.md`. It is mutually exclusive with the JSON
  `requirements` field.
- `--name N` defaults to `sprint-YYYY-MM-DD`; not valid with `--mode append`.
- `--days N` overrides the plan's `days` and must be 1..=31; not valid with
  `--mode append`.
- `--mode new` (default) starts a new sprint; `--mode append` adds items to the
  active sprint without creating another one.
- `--dry-run` validates and prints the preview; it writes nothing. It checks
  `--name` as applying would: trimmed, not empty and not already used, and
  refuses a reused item that is missing, Done or Cancelled.
- `--json` prints machine-readable output.

### Behaviour

- New mode refuses when a sprint is already active; append mode requires one. That sprint keeps
  its goal and its dates: `goal` and `days` of the plan have no effect then.
- On apply, the document is written before the transaction. If the document
  cannot be saved, nothing is created. If the transaction fails after the
  document is saved (for example a race with another process), the document
  remains.
- In append mode an existing `requirements_path` is kept unless `--doc` is
  passed explicitly.
- An existing document gets a `-2`, `-3`, … suffix.
- New items are attached to the sprint in the `backlog` status, matching the
  TUI planner. Reused items keep their fields, except for a `machine` or a `difficulty` in
  the plan, and their points always stay those on the board; they get `sprint_id` set in the
  same transaction. Reused items keep their dependencies and only gain the ones that the plan
  names; the TUI plan preview shows each item's `id` and dependencies too.
- Dry-run output includes `mode` and each item's `existing_key` and `machine`, and its
  `difficulty` if the plan has one. A reused item's `points` and `total_points` show the
  points it has on the board; when the plan wrote different `points` for it, the item has
  those in `ignored_points` and a warning says that they do not take effect. Each item's
  `id` and `depends_on` are in the text and `--json` preview when the plan has them.
- If the plan changes a reused item's difficulty so that it is too hard for its machine, the plan
  is still applied and warns like `item edit`; `warnings` in `--json` (dry run or applied) holds
  those warnings, and the text preview shows them under `warning:`. The same warnings carry
  points that a reused item ignores.
- `--dry-run --json` returns:

```json
{
  "dry_run": true,
  "mode": "new",
  "board": "demo",
  "sprint": { "name": "...", "goal": "...", "days": 14,
              "item_count": 3, "total_points": 8 },
  "items": [ ... ],
  "requirements_path": "docs/requirements/sprint-2026-12-10.md",
  "warnings": []
}
```

- Applying with `--json` returns
  `{ "mode": "new|append", "sprint": ..., "items": [...], "reused": [...],
  "requirements_path": ... }`. Its new and reused items are printed as `item show --json` does,
  and an item that waits for something has its blockers in `depends_on` as keys. A plan without
  `depends_on` keeps the old shape.

## Other commands

| Command | Purpose |
|---|---|
| `standup [--since 24h] [--out FILE] [--json]` | Daily report |
| `report snapshot [--json]` | Record today's remaining/done points (active sprint) |
| `report burndown [--sprint NAME] [--format md\|json] [--out FILE]` | Sprint burndown report |
| `report cfd [--sprint NAME] [--format md\|json] [--out FILE]` | Cumulative flow: items per status per day |
| `report velocity [--last N] [--format md\|json] [--out FILE]` | Recent closed sprints: committed, done, completion |
| `report cycle [--format md\|json] [--out FILE]` | Lead/cycle time for Done items |
| `report flow [--sprint NAME] [--format md\|json] [--out FILE]` | Stage times of Done items by machine, rework counts and merge capacity |
| `report aging [--hours N] [--stale] [--format md\|json] [--out FILE]` | In-flight items by time in their status; `--hours` is a whole number of at least 1 |
| `report impediments [--sprint NAME] [--format md\|json] [--out FILE]` | Blocked periods with reason, raiser, duration, resolution |
| `retro write [--sprint NAME] [--draft\|--from FILE] [--out FILE] [--force] [--edit] [--json]` | Write a sprint's Retrospective; `--draft` lets the planner draft the notes |
| `retro add-action [--sprint NAME] TEXT [--priority N] [--points N] [--accept TEXT] [--json]` | Record a retrospective action as an `improvement` backlog item |
| `retro actions [--all] [--json]` | List retrospective action items (open by default) |
| `sprint review [--sprint NAME] [--feedback TEXT ...] [--out FILE\|--print] [--force] [--json]` | Sprint Review: write the Increment summary and add feedback to the backlog |
| `requirements list [--json]` | List saved requirements documents (read-only) |
| `requirements show <stem\|file> [--json]` | Print one saved requirements document (read-only) |
| `export --format md\|json\|csv\|html [--out FILE] [--include-events]` | Whole-board snapshot (read-only; events are JSON-only); Markdown ends with a `## Cancelled` section when there are cancelled items |
| `import markdown --from FILE\|- [--sprint S] [--dry-run] [--json]` | Import unchecked checklist bullets |
| `import github --repo OWNER/REPO [--label L] [--state open\|all] [--limit N] [--sprint S] [--dry-run] [--json]` | Import issues via `gh` |
| `backup [--out FILE] [--json]` | Versioned full-board backup, including sprint/event history, burndowns and follow-ups; `--out` replaces a regular file as a whole or not at all and writes a symbolic link, pipe or device through (read-only) |
| `restore --from FILE\|- --as-slug SLUG [--repo-root PATH] [--dry-run] [--json]` | Restore a backup into a new board; the slug and item keys must be in the usual shape; Herdr links, queues, results of checks and reviews, and what other machines have are not restored |
| `push [--dry-run\|--yes] [--json]` | [Push](#push) what is merged into the Base Branch; only when the user asks, also with `--yes`; `--dry-run` only shows it |
| `sync [--watch] [--interval D] [--notify] [--capture] [--json]` | Map Herdr agent states onto linked items |
| `watch install\|uninstall` | Set up or remove the background timer, with the live connection if there is a hub; a human decides that |
| `watch status [--json]` | Whether the background timer and the live connection work, and when the timer last ran (read-only) |
| `watch run` | What the background timer runs; agents must not run it |
| `hub status [--json]` | The machines that are connected through a hub, and whether this one can reach it (read-only) |
| `hub connect CODE\|-` | Connect this computer; `-` reads the code from stdin; adds the live connection if the background timer is installed; only when the user asks |
| `hub invite NAME` | Register another machine and print its connection code, once; leave it to the user |
| `hub away [NAME] [--keep] [--yes] [--json]` | [Take another machine out](#machines) for a while, or this one without a name, and hand its unfinished items over; only when the user asks |
| `hub back [NAME] [--json]` | Say that it is back; only when the user asks |
| `hub machine NAME [--alias TEXT\|--clear-alias] [--color COLOR\|--clear-color] [--json]` | [How the board shows a machine](#hub-machine): without the flags for it only reads; change it only when the user asks |
| `hub revoke NAME` | Remove another machine; only when the user asks |
| `hub disconnect [--force]` | Delete the token and the key of this computer, and remove the live connection; `--force` gives up the items from other machines; only when the user asks |
| `hub run` | The live connection, which launchd or systemd runs; agents must not run it |
| `hub follow [BOARD]` | On a machine that has joined a board: have the Base Branch here follow the main machine now, or say why it stays as it is; happens by itself every minute |
| `badges` | Publish Herdr pane/workspace tokens |
| `boards [--archived] [--json]` | List active (or archived) boards with sprint, progress and what waits for the human (read-only) |
| `boards rename <name> [--json]` | Rename a board's display name |
| `boards archive [SLUG] [--json]` | Hide a board from repository auto-resolution |
| `boards unarchive [SLUG] [--json]` | Restore an archived board |
| `boards share [SLUG] [--json]` | Let the user's other machines see a board, through the [hub](#hub); only when the user asks |
| `boards unshare [SLUG] [--json]` | End that, and have the hub delete its copy; only when the user asks |
| `boards join [SLUG] [--json]` | Show the shared board of another machine in this clone of its repository; only when the user asks |
| `boards leave [SLUG] [--json]` | End that, and delete the copy here; only when the user asks |
| `boards delete <SLUG\|ID> [--yes] [--with-backups] [--json]` | Delete a board and all its data, after a last backup if `[backup] dir` is set; only when the user asks |
| `config list [NAME] [--json]` | [Every setting](#config-list) with what it can be, its default and its value now; `NAME` is a section or a setting, such as `machines` or `review.auto` (read-only) |
| `config template` | Print what a new `config.toml` starts with, with its comments (read-only; does not read the configuration) |
| `doctor` | Print Herdr/plugin diagnostics, with the versions of Herdr and Git (read-only); the first line is that of `--version` |
| `--version` | Version and commit of this build, such as `herdr-scrum 0.5.0 (6f2e672)`; only the number without Git information, `(debug)` for a debug build |
| `board [--overlay]` | **Interactive TUI**; agents must not run it. `--overlay` shows it in its one Herdr pane, which it moves to the pane with the focus |
| `startup` | Herdr startup hook; agents must not run it |
| `agent-event` | Herdr event hook for agent status changes; agents must not run it |

### `requirements` JSON shapes

`requirements list --json` reads `docs/requirements/` under the current board's
repository root (the directory does not have to exist; an absent directory
lists as empty):

```json
{
  "repo_root": "/path/to/repo",
  "requirements": [
    { "name": "sprint-2026-12-10",
      "path": "docs/requirements/sprint-2026-12-10.md",
      "modified": "2026-12-10T09:00:00Z" }
  ]
}
```

`requirements show <name> --json` accepts the file stem or the full file name
and returns the document verbatim. It never joins a user-supplied path, so
names such as `../secret` fail rather than escaping the directory:

```json
{
  "name": "sprint-2026-12-10",
  "path": "docs/requirements/sprint-2026-12-10.md",
  "content": "# Spec ...\n"
}
```

### Importing items

- `import markdown --from FILE|-` reads unchecked `- [ ]` / `* [ ]` bullets.
  Checked items and plain text are ignored.
- `import github --repo OWNER/REPO` shells out to `gh issue list`. `gh` must
  be installed and authenticated. Issues become tasks unless a label named
  `bug` is present (case-insensitive). `external_ref` is
  `github:owner/repo#N`; issues already imported with that ref are skipped.
  Issue bodies are stored in the description under an "untrusted external
  text" warning and truncated at 8000 characters.
- Both importers accept `--dry-run`, `--json` and
  `--sprint auto|current|backlog` (default backlog). The JSON result includes
  `imported` keys, `titles`, `skipped` refs and `truncated` refs.

### Retrospectives

`retro write` writes `docs/retro/<sprint-name>.md` (or `--out`) with sprint
dates, goal, capacity, committed points, velocity, remaining points at close,
completed and returned items, every Rework and Impediment, the time in each
stage, and sections for the human's notes. A cancelled sprint records no
velocity, so its document has no Velocity line. Defaults to the active sprint,
then the most recently closed one; `--sprint NAME` selects explicitly.
If the file exists it fails unless `--force`; `--edit` opens `$VISUAL`/`$EDITOR`
and requires a terminal. The file is written even if `--edit` is rejected for
a missing terminal. It lists open action items from earlier retrospectives
and this sprint's own actions.

`retro write --draft` has the planner backend draft the notes, which can take
minutes. Without a terminal, or with `--json`, it only prints them and writes
nothing (`written: false`, `draft`, `markdown`). The conclusions are the human's:
show them the draft, let them change it and choose the actions, then pass the
result with `retro write --from FILE` (`-` for stdin). Actions marked `[x]` become
`improvement` items in the Product Backlog; the JSON result lists them under
`actions`. Never mark an action yourself. In a terminal, notes that were not written are
kept, and the next `retro write --draft` goes on from them.

Writing either document records that the event was held, which stops the
Facilitator's reminders. `retro write --draft` without a terminal and
`sprint review --print` do not, and neither does a document that is kept.

`retro add-action` and `sprint review --feedback` write to the Product
Backlog, so run them only when the user asks. `sprint review --print --json`
is read-only apart from feedback and is safe for summarizing the Increment:
`increment` (Done items meeting the DoD), `excluded` (Done but failing or
bypassing the DoD, with `reason`), `unfinished`, `feedback`,
[`follow_ups`](#follow-ups), `goal_progress` and `tag`, which is `null` when the sprint has no tag.

### Capacity and WIP warnings

- `sprint start` / `sprint schedule` / `sprint edit` accept `--capacity N`
  (story points); `--clear-capacity` removes it. Capacity is reported by
  `sprint current` and never blocks a move.
- `[wip_limits] in_progress` and `[wip_limits] review` set soft limits.
  `item move`, a plain `item start` (without `--queue`) and `item unblock` print a
  warning on stderr when the machine they put work on exceeds its limit; the command
  still succeeds. Only the [start queue](#start-queue) keeps to `in_progress`. The TUI
  shows `WIP over: ...` in its status line, and the warning after a start or unblock in
  its status line too. Archived items are not counted.
- `in_progress` counts the items at work on each [machine](#machines) by itself, and
  `[wip_limits.machines]` can give one another number. Everywhere the count is the same: the
  items In Progress on a machine, plus those that will be in a moment — on this computer
  those whose agent the start queue is starting, and on another machine those dispatched
  there that have not started yet. Items without a machine count for this computer. A move
  only warns about the machine of its item: `In Progress has 3 item(s) on mini; the WIP limit
  there is 2`. `item start`, `item start --on` and `item unblock` warn about the machines of
  their items, once for each machine in a batch. When the count includes items that have not
  started yet, the warning says so: `mini has 2 item(s) In Progress or on their way; the WIP
  limit there is 1`, or here `In Progress has 2 item(s), including those still starting; the
  WIP limit is 1`. On the machine that an item was dispatched to, `item unblock` does not
  warn: its main machine keeps the count. `review` counts the whole board.

### `report` shapes

`report snapshot --json` returns the snapshot just written, or `null` when no
sprint is active:

```json
{ "sprint_id": 1, "day": "2026-12-11", "remaining_points": 8, "done_points": 5 }
```

`report burndown --format json` returns
`{ "sprint": ..., "snapshots": [{ "day": "...", "remaining_points": 8, "done_points": 5 }] }`.
Without `--sprint`, it uses the active sprint, then the most recently closed
one. Repeated snapshot writes on the same day update that day's row.
Snapshots are also written best-effort by `sync`, TUI reloads and
`sprint close`.

`report cfd --format json` returns
`{ "sprint": ..., "points": [{ "day": "...", "counts": [["backlog", 2], ["ready", 1], ...] }] }`.
Counts are replayed from each item's `to_status` events for the days between the
sprint start and today (or its end date when closed). It counts items currently
in that sprint and not archived, so a closed sprint whose items moved away can
undercount.

`report velocity --format json` returns
`{ "sprints": [{ "name": "...", "committed_points": 8, "velocity_points": 5, ... }] }`
for closed sprints, newest first. `committed_points` is `null` for sprints
closed before the column was introduced.

`report cycle --format json` returns
`{ "items": [{ "key": "S-1", "lead_minutes": 120, "cycle_minutes": 60 }], "summary": { "count": 1, "average_lead_minutes": 120, "median_lead_minutes": 120, "average_cycle_minutes": 60, "median_cycle_minutes": 60 } }`.
Lead runs from `created_at` to completion; cycle from the first `in_progress`
event to completion.

`report flow --format json` returns the stage times of a sprint's Done items:

```json
{
  "sprint": { "name": "s1", ... },
  "items": [
    { "key": "S-1", "development_minutes": 30, "review_minutes": 60,
      "merge_minutes": 30, "total_minutes": 120, "reworks": 1,
      "machine": "mini", "machine_alias": "M6 主机", "points": 3 }
  ],
  "summary": {
    "completed": 1,
    "development": { "count": 1, "median_minutes": 30, "average_minutes": 30,
                     "longest_minutes": 30, "longest_key": "S-1" },
    "review": { "count": 1, "median_minutes": 60, "average_minutes": 60,
                "longest_minutes": 60, "longest_key": "S-1" },
    "merge": { "count": 1, "median_minutes": 30, "average_minutes": 30,
               "longest_minutes": 30, "longest_key": "S-1" },
    "total": { "count": 1, "median_minutes": 120, "average_minutes": 120,
               "longest_minutes": 120, "longest_key": "S-1" }
  },
  "machines": [
    { "machine": "mini", "machine_alias": "M6 主机", "completed": 1,
      "development": { ... }, "review": { ... }, "merge": { ... }, "total": { ... } }
  ],
  "merge_capacity": {
    "merges": 3, "gaps": 2, "average_gap_minutes": 30.0,
    "merges_per_hour": 2.0, "average_in_progress": 1.5
  }
}
```

Without `--sprint` it uses the active sprint, then the most recently closed one. Only Done
items of the sprint are listed; Cancelled items are left out and archived Done items count.
Development runs from the first In Progress to the first Completion Report; review and rework
from there to the last approval; merge and queue from that approval to Done, and is `null` for
an item that did not go through a merge step; total from the first In Progress to Done (the
cycle time). A stage with nothing to measure is `null` and does not count in its statistics.
`reworks` counts the Rework events in the item's history. The Markdown shows a Machine by its
alias (on a joined board, the aliases from its copy, as on the board); JSON keeps the real name
in `machine` and has `machine_alias` (`null` if there is no alias), and the same median,
average and longest statistics per stage for each Machine. Time an agent waits for approval in
Review counts as review and rework, as in the stage times (ADR 0006). The stages and summaries
follow the rules of `report flow` in `docs/reports.md`.

`merge_capacity` measures consecutive merges of the sprint's items for which the later item was
already waiting in the Merge Queue when the earlier one completed: `gaps` such pairs,
`average_gap_minutes`, `merges_per_hour` (gaps per hour of those gaps) and
`average_in_progress`, the average number of items In Progress during those gaps, weighted by
their actual overlap in seconds. The values are `null` when there is no such pair (`gaps` is
`0`); `merges` is the number of completed items whose Finalizer actually merged a branch. An
item whose merge was cancelled and was then moved to Done, or whose Finalizer only cleaned up
without a branch, has no merge stage and does not count as a merge. `report flow` also accepts
`--out FILE`; `--format md` (the default) prints Markdown.

### `standup --json` shape

```json
{
  "generated_at": "...",
  "since": "...",
  "yesterday": [
    { "key": "S-1", "title": "...", "status": "review", "points": 3,
      "agent": null, "agent_status": null, "machine": null, "note": null }
  ],
  "today": [ ... ],
  "blockers": [ ... ]
}
```

`yesterday` = items that reached Review or Done inside the window; `today` =
items currently In Progress; `blockers` = every Blocked item, with a note
saying whether a human or an agent owns the block, also while an
agent [waits in Review](#an-agent-that-waits-in-review). `agent_status` is what the
item's agent is doing now, such as `working` or `blocked`, or `checking` if it has ended
its turn until the checks of the item are through, or `queued` while these wait for
[their turn](#check-queue). It is `null`, and the
Markdown has only the agent's name, if Herdr does not list that agent or the item
belongs to another Herdr session. For a board of another Machine it is what that one
has written down, up to ten seconds ago or more. `machine` is the name of the Machine that works on
the item when that is another one, and `null` when it is worked on here; the
Markdown and the board's standup say `(on NAME)` after the status, as the daily
standup digest does. `--since` accepts a positive duration such as `24h`, `7d`
or `90m`, or an RFC3339 timestamp in the past; negative and future values are
refused with those examples.

### Automatic Review

With `[review] auto = true` (or `[boards.<slug>.review] auto = true`), an explicit
move to Review runs the Definition of Done checks in a Herdr tab and then starts a
Reviewer. A rejected item goes back for Rework, up to `max_rework` times in a row; so
does one with a failed check under `enforce = "block"`. An approved one stays in Review
for the human, unless `[review] auto_done = true` [accepts it](#automatic-acceptance).

- `item move <key> review` and `item review finish` print what happens next, such as
  `running the DoD checks in tab ID`, `starting a Reviewer from tab ID`, `returning it
  for Rework from tab ID` or `accepting it from tab ID`. `the next sync ... (REASON)`
  means that Herdr cannot be reached, for example from a sandbox, or that the item's
  agent runs in another Herdr session, whose sync does it. If that session has ended, any
  other one goes on at once. `<key> needs you: ...` means that it is the human's turn. With
  `--json` that goes to stderr.
- A move that `sync` makes because the agent stopped does not start it. Nothing follows
  from a review that a human starts, nor from `item check`, unless Automatic Review is
  waiting for those checks.
- A report without a new commit since the last Rework is not reviewed: the item stays in
  Review and the human is notified. Reporting once more without a new commit does
  nothing. Outside of `worktree` mode, uncommitted changes count as new work.
- `item show --json` → `auto_review` is `null` or an object with `step` (`checking`,
  `asking` for a Reviewer, `reviewing`, `checking_quota`, `returning`, `accepting`,
  `approved` or `stopped`), and when it stopped `stop_cause` (`no_new_commit`, `rework_limit`,
  `no_verdict`, `no_check_result`, `not_accepted`, `not_prepared` or `failed`) and `note`.
- `item show --json` → `check_round` is `null` or an object with `state` (`pending`,
  `running`, `passed`, `failed`, or `cancelled` when the run was interrupted),
  `commit`, `tab_id`, `note` and `ahead`: how many other runs come first while it waits in
  the [Check Queue](#check-queue), `null` if it does not. It belongs to the work In Progress or to one Review visit;
  only a round that still runs is taken along to Review.
- While the checks of an item run at another [machine](#machines), `check_round` is `null` and
  `dispatch.check` is `{"state": "running"}`, or `{"state": "queued", "ahead": 2}` in the Check Queue
  there. Without `--json`, `item show` has the same line `dod checks` for both. There is no
  `dispatch.check` once they are over, or if one of the two machines has an older version.
- `item show --json` → `acceptance_ahead` is how many other runs come first while the item
  waits in the [Check Queue](#check-queue) to be accepted, `null` if it does not. `item show`
  says `queued to be checked (2 ahead)` under `dod checks` meanwhile. On a copy of a board of
  another machine, it is what the main machine has written down, so it can be a little late.
- `dod.checked_commit` is the commit of the last results, `null` if the checkout had
  uncommitted changes. `dod.entries[].check_failure` has `command`, `exit_code`
  (`null` after a timeout) and `output`, the end of what the check printed.
- A check that has passed on a commit is not run on it again, neither here nor by the
  Done gate, unless its command has changed. In `worktree` mode, once every check has
  passed on the item's commit, the briefs tell the Reviewer and, if the Base Branch has
  no new commits, the finalizer not to run them again either.
- While the checks run or are queued, `item move <key> done` fails without `--force`.
- In `worktree` mode, nothing is checked in the main checkout if the item's branch exists and
  is not checked out. `item check` and, with `enforce = "block"`, `item move <key> done` fail
  with `<key> cannot be checked: its branch has no worktree here; open it again with ...`, and
  Automatic Review stops with that as its `note`. Run the command, then try again; it creates
  the worktree again at the path that the board recorded, even if Herdr now creates worktrees
  in another directory. If only
  the directory was deleted and Git still has the worktree on record, it is created again at
  its old path instead, with a warning that uncommitted changes that were in it are gone;
  only that registration is cleared, and a locked worktree is left alone with a refusal that
  says why. If the directory exists, but another branch or a detached HEAD is checked out in
  it, nothing is changed: the refusal gives the `git -C ... switch ...` command that
  switches it back. If all checks have passed on the commit of the branch, `item move <key>
  done` works without a worktree. It also does if the Base Branch has all commits of the branch
  already; the checks are skipped then, with a warning.

`item check <key>` runs the checks in the foreground, with `auto` on or off, for an item
that is In Progress or in Review. `--json` prints `{"key", "passed", "commit",
"results": [...], "not_run": [...]}` and sends the output of the checks to stderr.

- It stops at the first check that fails, also when it times out or cannot start; the checks
  after it do not run. The output names them and the check that stopped the run, and tells
  how to run all of them with `--all`. A check that did not run has no result: it counts
  neither as passed nor as failed, `item show`, `item show --json` (`check_passed: null`) and
  the details show it as `[ ]`. `not_run` lists the checks that did not run, each with `text`
  and `command`. The total on the last line of the output and the total in the item's history
  count them as well, and the history note ends with `; not run: N`, such as `2/6 DoD checks
  passed on 1a2b3c4; failed: clippy; not run: 3`. A run in which every check ran reads as
  before.
- `--all` runs every check even after one fails, so that one run shows every failure. The
  checks of Automatic Review (`item check <key> --round ID`) and those that accepting an item
  still does always run every check, so that the item goes back to its agent with all reasons
  at once.
- Before the report, a `warning:` on stderr says that the results will not count: the
  checkout has uncommitted changes (`commit` is `null` if it had them from the start) or
  has changed during the run. The exit code is still 0 if all have passed.
- If the item is moved away during the run, or reported on another commit, the run has no
  result. It then exits with an error even if all have passed, and prints nothing on stdout
  with `--json`. The error (`the checks of <key> have no result: ...`) says why and what to
  do next.
- It is refused while the checks of the item already run or are queued. A report meanwhile
  does not start a second run of the same commit: Automatic Review waits for the first one.

#### Check Queue

With `[dod] max_running = N`, at most N items are checked at a time on this computer, first
come, first served and across all boards. The others wait: `item check`, Automatic Review, and
`item move <key> done` if it still has something to check.

- `waiting for other checks on this computer: 2 ahead` says how many come first, those that are
  running included. `item check` prints it with the output of the checks, so with `--json` on
  stderr, and `item move` always on stderr. Just let the command wait: a run that is stopped
  loses its place, and the next one starts at the end of the queue.
- Meanwhile `item show` says `queued to be checked`, and `check_round` has the `state` `pending`
  with the number in `ahead`. An acceptance that waits for its checks has no such pending round
  and puts the number in `acceptance_ahead`. The item stays in its column and is not Your Turn.
- With a limit greater than 1, a run that waits for a checkout directory that another run uses
  does not take a place, so runs in other directories can go on before it; the order is
  otherwise still first come, first served. In `worktree` mode each item has its own checkout,
  so nothing changes there.
- The time in the queue does not count towards `timeout_secs`. Checks that have all passed on
  the commit do not wait.
- The setting counts only in the global `[dod]` of the computer that runs the checks, never under
  `[boards.<slug>.dod]`; `doctor` shows it. Commands that you run without `herdr-scrum` are not
  in the queue.

### Automatic Acceptance

With `[review] auto_done = true` (or `[boards.<slug>.review] auto_done = true`), an item
that a Reviewer approves is accepted without the human, as `item move <key> done` would:
with the Definition of Done checks and the finalizer. This also applies to reviews that
a human starts, with `auto` on or off. `doctor` lists the boards.

- It is a step of its own (`auto_review.step` is `accepting`), taken from a Herdr tab
  by whichever process reaches Herdr first, normally the next sync.
- Only the reviewed commit is accepted. A new commit, uncommitted changes in the
  checkout (new files included, whatever `status.showUntrackedFiles` says), a repository
  without a commit, an open dependency, a failed DoD check with `enforce = "block"` or a
  finalizer that cannot start leave the item in Review: `auto_review.stop_cause` is
  `not_accepted`, `note` says why, and the human is notified once. A failed merge is
  reported as after any acceptance, unless the item has to change (see below). Nothing
  else is tried again.
- `item move <key> done` does not check dependencies: the human decides whether to accept
  an item before those it depends on.
- With `auto` on, `item finalize fail --needs-rework --note "..."` has the item returned
  for Rework, because it cannot be merged without a change to its code. The note is the
  reason, and the agent is told to merge the Base Branch into the item's branch first.
  `auto_review.step` is `returning` until then. It counts towards `max_rework`: when none
  is left, `stop_cause` is `rework_limit`, and `note` begins with `the merge failed:`.
  The history has `finalize_failed`, then `auto_rework_requested`, whose note says that
  the merge failed.
- The human comes first: `item move`, `item rework`, `item review start` and `item review
  cancel` end it, also while an item waits to be returned after a failed merge. Once the
  finalizer has started, `item review cancel` fails, and `item finalize cancel` stops the
  merge. With `auto` on, a new report starts another review.
- <a id="reported-during-a-merge"></a>With `auto` on, a report that comes while the finalizer is
  at work starts no review; `item move <key> review` says `<key> is being merged; Automatic Review
  looks for new commits after that`. There is nothing to do for the agent. What was reported is
  checked and reviewed once the finalizer has ended its turn, unless it has no new commits: then the
  merge goes on. The same holds for a report after `item finalize cancel` while that finalizer is
  still at work: `<key>: Automatic Review begins once the Finalizer of its last merge is gone`.
- While another item is being merged, the accepted one waits in the [merge
  queue](#merge-queue), with `auto_review.step` still `accepting`. When its turn comes, the
  commit, the checkout and the dependencies are checked again. If something has changed, it
  stays in Review like any other that cannot be accepted.
- What was approved before `auto_done` was turned on stays with the human.
- `item show` prints `accepted: automatically (...)`; with `--json`,
  `automatic_acceptance` is that event or `null`. The history has it as `auto_accepted`,
  and what went wrong as `auto_done_failed`.

### Agent review

`item review start <key>` only accepts an item in `Review`. It starts an
independent reviewer agent in its own pane (never the implementing agent) and
sends it a brief with the acceptance criteria, the checkout, and a one-time
`--token`. The brief tells the reviewer to stay read-only, to run its tests with the first of
these commands, and to end with exactly one call of the others:

```bash
herdr-scrum --board <slug> item review test <key> --token <token> -- cargo test   # each test
herdr-scrum --board <slug> item review finish <key> --verdict approved --note "..." --criteria-json '[...]' --token <token>
herdr-scrum --board <slug> item review finish <key> --verdict rejected --note "..." --criteria-json '[...]' --token <token>
```

- If the acceptance criteria or the description have changed since the work on the item began, the
  brief has the earlier text as well, with who changed it. Coming back from Blocked or for Rework
  does not begin the work anew. A change by an agent stays until the item is accepted, also when
  the item goes back to Ready and is started again; accepting the item settles earlier changes.
- `--criteria-json` has one object per acceptance criterion:
  `{"index": 1, "met": true, "note": "..."}`, with the number from the brief, or with
  `text` instead of `index`. `note` is optional.
- `approved` fails, and records nothing, while a criterion is unmet or missing from
  `--criteria-json`. `rejected` may leave criteria out.
- `--dod-json` has the same kind of object per Definition of Done entry. If the brief says
  that the checks have passed on the commit under review, their entries may be left out,
  and the verdict is completed from the results: `item review show --json` has them in
  `dod` with `checked_commit` instead of a `note`, also while the review is pending. What
  the reviewer reports about such an entry replaces that. In `item show` they count as
  `check_passed`, not as `review`.
- `item show --json` returns `criteria`: `[{"text", "met", "note"}]`, where `met` is
  `null` until a reviewer has judged that text. `item review show --json` has the
  verdicts of every round in `criteria`.
- The brief says what is worth a rejection: a criterion or Definition of Done entry that is
  not met in situations that really occur, a defect with real consequences, broken existing
  behaviour, missing evidence or, in `worktree` mode, a dependency on uncommitted changes.
  Smaller problems that are worth handling later go with an approval as
  [follow-ups](#follow-ups). The brief lists those that the item has already.
- After a Rework the brief lists every reason since the item was last accepted
  (`rework_requested` and `auto_rework_requested` events), for the reviewer to check first.
- `item show` prints the state of the last review with its whole note; with `--json`,
  `review` is that round or `null`, in the format of `item review show --json`. In `Review`
  only a round of the current visit counts.
- `approved` leaves the item in `Review` and marks it `agent approved`. With
  `[review] auto_done = true` the board [accepts it](#automatic-acceptance) next. The
  command does not do that itself, so what it prints still shows the item in `Review`.
- `rejected` leaves the item in `Review` with the reviewer's note; a human
  decides whether to return it with `item rework`. If Automatic Review started the
  reviewer, it returns the item itself.
- The token is never printed by `--json` and never appears in `item review
  show`; only the reviewer's prompt carries it.
- <a id="fallback-reviewer"></a>With `[review] fallback_agent = "pi"`, that agent reviews while
  Codex, the configured `agent`, has used 90% or more of its 5-hour or weekly quota or cannot
  work any more. The quota is looked up for each review that starts, so `item review start`
  without `--agent` and `--agent-arg` can take some seconds longer; with either of them, the
  chosen agent reviews. If the quota cannot be looked up, the last shortage that a review on any
  board recorded (`instead_of`) decides: while its `resets_at` is still ahead, the fallback
  reviews; once it has passed, or if no shortage was ever recorded, Codex reviews. If the quota
  runs out during an automatic review (`auto_review.step` is `checking_quota` for a moment), the
  round is cancelled and the fallback reviews the same commit, once and without the human. The
  same happens when the Reviewer stops without a verdict, the quota cannot be looked up, and the
  recorded renewal is still ahead.
- A review in `item show --json` and `item review show --json` has `agent_kind`, `null` in some
  old rounds, and `instead_of`: `null`, or for the fallback why the configured agent does not
  review, with `agent_kind`, `used_up`, `used_percent`, `window_minutes` (300 or 10080) and
  `resets_at`, the last three `null` if they are not known. The `review_requested` event says
  it in words.
- A pending review whose reviewer exits without a verdict is cancelled by
  `sync` / TUI reload after a short grace period. `item review cancel` clears
  it explicitly. After an approval that is about to be accepted automatically, it leaves
  the item to the human; it fails if the finalizer has already started.
- <a id="reviewer-tests"></a>A reviewer that has ended its turn until its tests are through has
  not stopped, if it runs them with `item review test <key> --token T -- COMMAND...`:
  `auto_review.step` stays `reviewing` and the item is not the human's turn. The command and what
  counts are the same as for [the tests of a finalizer](#finalizer-tests). It fails without
  running anything if the review is over or has another token.
- While a review is pending, `item rework`, `item review start` and, with a finalizer,
  `item move <key> done` fail. The exception is one that Automatic Review has given up
  on (`auto_review.stop_cause` is `no_verdict`): these commands cancel it and go on.
  Until then its reviewer can still record a verdict; afterwards `item review finish`
  fails.
- A pending review is also cancelled when the item leaves Review (accepted,
  blocked, moved back, or cancelled).

### Done finalize gate

With `[finalize] agent` configured, a `Review -> Done` move starts a finalizer
agent instead of moving the item:

```toml
[worktree]
base_branch = "main"      # default: the main checkout's current branch

[finalize]
agent = "claude"          # unset: Done is immediate
merge_args = ["--no-ff"]  # default; for the merge into the Base Branch
prepare_ahead = false     # default; true tests the next item of the merge queue ahead
```

`[finalize] base_branch` is the former name and still works; `[worktree]` wins if
both are set. A board can have its own values, see
[Configuration](#configuration-relevant-to-agents).

`base_branch` counts when an item starts in `worktree` mode: its branch
(`scrum/<board>/<key>`) is cut from there and the Base Branch is recorded on the
item (`item show --json` → `.item.base_branch`). Later changes to the setting do
not affect it, and a restart keeps it while the item's branch exists. `item edit KEY
--base-branch BRANCH` changes the recorded branch and `--clear-base-branch` forgets it, without
touching the item's branch or its work. The start fails if that branch does not exist locally.
The item's own branch never counts: starting and
accepting fail with `the base branch of <key> is not known` if the main checkout is on it and no
other branch is recorded or configured.

In the item's worktree, the agent merges the recorded Base Branch into the item's
branch, runs the tests and then calls one of these. It skips the tests if its brief names
a commit that has passed every Definition of Done check and the merge leaves `HEAD` there:

```bash
herdr-scrum --board <slug> item finalize test <key> --token <token> -- cargo test   # each test
herdr-scrum --board <slug> item finalize finish <key> --note "..." --token <token>
herdr-scrum --board <slug> item finalize fail <key> --note "..." --token <token>
herdr-scrum --board <slug> item finalize fail <key> --needs-rework --note "..." --token <token>
```

`--needs-rework` says that no merge is possible without a change to the item's code. It
needs a note, and only has an effect if the item was accepted automatically and `[review]
auto` is on: [the item goes back to its agent](#automatic-acceptance). Otherwise the
command warns on stderr and records a plain failure for the human.

`finish`:

1. checks that the item's branch contains the current tip of the Base Branch. If
   not, it changes nothing, exits with an error and the round stays pending:
   merge and test again, then retry with the same token;
2. fails if the worktree has uncommitted changes or untracked files;
   <a id="only-what-was-accepted"></a>also if the branch has commits that are newer than the
   acceptance, whoever accepted the item and whether or not they were reported. The `note` names
   them. Merge commits do not count, but what they bring in from anywhere but the Base Branch
   does, so put what resolves a conflict into the merge commit. The human looks at the new commits
   and accepts the item again, or they are reviewed once the agent has reported them (with `auto`
   on). If they come while `finish` runs, the accepted work may be merged by then; the item stays
   in Review all the same. A queued item with such commits gets no finalizer at its turn;
3. merges the item's branch into the Base Branch with `git merge <merge_args>`.
   A checkout on the Base Branch is fast-forwarded; if that would overwrite
   uncommitted or ignored files, nothing moves and the finalize fails. Checkouts
   on other branches are not touched. `--squash` and `--no-commit` fail too;
4. removes the worktree with `git worktree remove <path>`;
5. clears the item link and moves Review -> Done;
6. deletes the item's local branch, whatever the main checkout is on. If the branch
   is checked out in another worktree, it stays and `finish` only warns (`--json`:
   `.warnings`);
7. closes the implementation workspace/tab. A removed worktree's workspace is
   closed as a whole, together with a finalizer running in it. Any other
   finalizer keeps its tab until the next `sync` / TUI reload. A board that is
   open in there moves to a tab of its own first.

An item is not Done without its merge: `item move <key> done` and `item finalize start` fail
with `<key> is not merged: ...`, and a queued merge fails with the same `note`, if the item's
branch has commits that the Base Branch lacks and is not checked out in the worktree that the
board has created. An interrupted `finish` can leave it like that, and so can a user who has the
branch in a directory of their own or in the main checkout: nothing is merged or removed there.
The message has the command that brings the worktree back. Run it only when the user agrees,
because it may end a merge that was left in there, or take the branch out of the user's checkout;
then the item can be accepted again.

If the message says that `the board has no record of starting the item`, somebody has worked on it
by hand. The board neither merges that branch nor removes its worktree, and the command in the
message merges the branch instead. That changes the Base Branch, so leave it to the user.

They fail with `<key> stays in Review: its repository <path> is not there, ...` if the board's
repository is missing and the item was started on a branch. Accept it again once the directory is
back.

A failure leaves the item in Review with a `finalize failed` event that says why,
and its workspace open. `item move <key> done --force` skips the gate and keeps the
item's worktree and branch; bulk Done is rejected while it is enabled.
[Automatic Acceptance](#automatic-acceptance) also goes through the finalizer, which may
then only add merges with the Base Branch to the reviewed commit. `sync` / TUI reload
cancels a pending finalize whose agent exited. `item finalize cancel` clears it
explicitly, also while its agent is still starting; the item stays in Review.

If the agent is still there but has ended its turn without `finish` or `fail`, the item
needs the human:

- `sync` / TUI reload records a `finalize_stopped` event and the human is notified once.
  An agent that got its brief less than 20 seconds ago is left alone.
- `item show --json` → `finalize` is `null` or the current round, and `item finalize show
  --json` has it in `current`. Its `state` is still `pending`, and `stopped_at` is set.
- `finish` and `fail` still work. When the agent goes on, `stopped_at` is `null` again.
- `item move <key> done`, `item rework` and `item review start`, which fail while the
  agent is at work, cancel the round and go on. `finish` and `fail` fail from then on.

<a id="extra-changes"></a>A merge commit that is newer than the acceptance can change files that had no
conflict. `finish` merges it all the same and says which files these are:

- It prints a line for each such commit, and its history gets an `extra_changes` event with the same
  text: `merge commit 1a2b3c4 also changes files that had no conflict: a.rs, b.rs; see` and a Git
  command that shows them. `item finalize show` prints that line too.
- `extra_changes` in `item finalize finish --json`, `item finalize show --json` and `item show --json`
  is a list, empty if there are none: `[{"commit", "files", "more", "command"}]`. `files` has at most
  eight of them, and `more` is the number of the others. The event in `events` has the same object.
- It needs nobody: no notification, and not the human's turn. If Git is older than 2.38, nothing is
  looked for and `doctor` says so. If Git fails or takes longer than 5 seconds, `warnings` says so.

<a id="finalizer-tests"></a>A finalizer that has ended its turn until its tests are through has
not stopped, if it runs them with `item finalize test <key> --token T -- COMMAND...`:

- The command runs in the current directory, with the output and the exit code of `COMMAND`: 127
  if there is none of that name, 128 and the number of the signal if one has ended it. Settings
  such as `RUST_TEST_THREADS=6` may come first. Anything else that a shell has to read goes into
  `sh -c '...'`. Several tests can run at the same time.
- It fails without running anything if the round is over or has another token.
- While it runs, `stopped_at` stays `null`, the item is not the human's turn and the next one in
  the merge queue does not start. The finalizer has a minute to go on after the last test has
  ended or its process was killed. A running `item check` of the item counts too.
- A finalizer that is waiting for approval or is gone needs the human at once, whatever runs. A
  test counts for `[agent_tests] max_mins` at most (60 minutes by default, 1 to 1440), and what it
  leaves running does not count.

#### Merge queue

A board merges one item at a time. `item move <key> done`, `item finalize start` and
[Automatic Acceptance](#automatic-acceptance) put an item in the queue while another one of
the same board is being merged. It has the order of the acceptances, and a restart does not
change it. Items without a branch to merge (`shared` and `per-item` mode) do not queue.

- `item move <key> done` prints `<key> is accepted; queued to be merged · 1 ahead`, with
  `--json` on stderr. In `item show --json` → `finalize` and `item finalize show --json` →
  `current` the round has the `state` `queued` and `ahead`, the number of items before it.
  `item finalize start --json` prints `{"key", "finalize"}` with that round.
- The next item gets its turn when a merge is done, has failed, was cancelled, or waits for
  the human because its finalizer has stopped, is waiting for approval or is gone. `finish`,
  `fail` and `cancel` start it from a Herdr tab of its own; if they cannot reach Herdr, the
  next sync does. Do not wait for it and do not start it yourself.
- `item finalize cancel` takes a queued item out; it stays in Review and the merge that is
  under way goes on. `item review cancel` does so only for an item that was accepted
  automatically. For one that a human accepted it fails, names `item finalize cancel <key>`
  and leaves the item in its place. The item also leaves the queue when it is returned,
  moved, archived, reviewed again or reported again, and with `item move <key> done
  --force`. Without `--force`, that command fails for an item that is queued already.
- The history has `finalize_queued`, then `finalize_requested`, or `finalize_cancelled` with
  the reason. If the finalizer does not start at its turn, that is `finalize_failed`, or
  `auto_done_failed` if the item was accepted automatically.

<a id="prepared-ahead"></a>With `[finalize] prepare_ahead = true`, the next item is prepared
ahead: as soon as the first `item finalize test` of the current merge begins, a second finalizer
merges and tests the next item on top of the commit of the current one, in a checkout of its own.

- The round stays `queued`. Its `prepared_ahead` is `null` or has `state` (`starting`, `preparing`,
  `ready` or `failed`), `after` (the key of the item that is merged first), `started_at`, `agent`
  and `note`. In text it is `preparing ahead · S-1 is merged first`, `prepared ahead · waits until
  S-1 is merged` or `could not be prepared ahead · counts once S-1 is merged`.
- That finalizer calls the same commands with its own token. As long as the other item is not
  merged, `finish` merges nothing and prints `<key> is prepared ahead; it is merged by itself once
  S-1 is merged`, and `fail` is not a failure of the item yet. With `--json` both print the
  `queued` round.
- When the other item is merged and the Base Branch has nothing else that is new, a `ready` item is
  merged at once without a test, a `failed` one fails, and a finalizer that is still at work goes on
  and merges the item with `finish`. In every other case what was prepared is void and the item is
  merged in the ordinary way. Its branch and worktree have not changed.
- The history has `preparing_ahead`, then `prepared_ahead` or `prepare_ahead_failed`, and
  `prepared_ahead_void` with the reason if it did not count.

### `push`

Sends the commits of the Base Branch that the remote lacks. It is the user's decision each time, and
`--yes` does not change that: pass it only if they have asked for this push. They can also confirm
it themselves with `>` on the board on the screen. Nothing else of herdr-scrum pushes.

- It asks the remote where its branch is, then prints the commits, the items and where they go.
  `--dry-run` ends there. Without `--yes` it asks once in the terminal; without a terminal it
  pushes nothing and exits with 1.
- It pushes exactly the commit that it has shown, never with force, and without tags. What was
  merged meanwhile is left for the next push.
- The remote and its branch come from Git: `branch.<name>.pushRemote`, `remote.pushDefault` or the
  upstream. herdr-scrum has no setting for it. When the remote has `pushurl` settings, the first
  push address is asked where the branch is instead of the address it fetches from; with several
  push addresses it is the one compared with, which `compared_with` names in `--json`.
- When the remote branch has commits that the Base Branch lacks, the command that merges them uses
  the address that was asked. The user name of an `ssh` address (`git@host:path`,
  `ssh://git@host/path`) stays in the command, because the remote needs it; a password and the user
  name and password of other addresses, such as `https`, are never shown. The board's "not pushed"
  count counts against the same address: when the push address differs from the fetch address, the
  count appears only after a question or a push has learned where the branch is there; a question
  that finds no branch there makes every commit merged into the Base Branch count as unpushed.
  Until then it is not shown, because a `git fetch` from the fetch address says nothing about the
  push address. What is kept of a push address contains no password, and differs with the user name
  of an `ssh` address, so changing only that user name hides the old count until the new address is
  asked.
- It exits with 1 and pushes nothing if no remote is set, if the remote has commits that the Base
  Branch lacks, if it does not answer within a minute, if Git would need a password, or if the
  `pre-push` hook or the remote refuses. The message says what the user can do. Do not do it for
  them: no merge, no `--force`, no `git push`. The advice about a password is shown only when Git
  could not log in; when a hook or the remote refuses, or that cannot be told, only what Git says
  is shown. To tell, Git is asked again in English (`LC_ALL=C`) with `--dry-run --no-verify`, so
  no hook runs then.
- What Git and the hook write goes to stderr as it is, without a user name or a password from the
  address. A push that takes longer than 30 minutes is ended, the hook included.
- It is refused for a [joined board](#machines): only its main machine pushes.
- The history of each item gets a `pushed` event, such as `Ann pushed it to origin/main at 80fc2be`.
  It begins with `an agent of` if the command ran in the pane of an agent of the board.

With `--json`, stdout has only this, also if there is nothing to push (`commits` is 0):

```json
{
  "board": "my-repo",
  "branch": "main",
  "commit": "80fc2bed...",
  "remote": "origin",
  "addresses": ["github.com:me/my-repo.git"],
  "remote_branch": "main",
  "remote_commit": "1a2b3c4d...",
  "commits": 5,
  "items": [{ "key": "S-12", "title": "Retry failed uploads", "status": "done" }],
  "pushed": true,
  "left": { "commits": 0, "items": [] }
}
```

`remote_commit` is `null` if the push creates the branch. `left` is what was merged after the plan
was made, and is missing if nothing was pushed. `compared_with` is present only when there are
several push addresses; it is the first one, which was asked where the branch is. An item is listed
if the board has merged it, if a merge commit names its branch, or if it is Done and its branch is
among the commits; `status` is where the board shows it.

### `sync`

`sync` is normally driven by the board/Herdr workflow: the plugin's event hook
applies every status change of a linked agent at once, so agents need not run
`sync` for their own status. It maps
`working → In Progress`, `blocked → Blocked (by agent)`, and `done`/`idle →
Review`; an item never goes straight to Done. An item that `sync` moves to Review
is marked as having no Completion Report, because its agent only stopped. An agent
that ends its turn while `item check` runs for its item has not stopped: the item stays
In Progress until a minute after the checks have ended. So it is while they are queued,
and with [`item test`](#item-test).
In Review, a blocked agent [only changes where the item is shown](#an-agent-that-waits-in-review).
`--json` returns the list of changes (empty when nothing changed).

<a id="item-test"></a>`item test <key> -- COMMAND...` is for any other command that the agent of an
item waits for in the background:

- While it runs, an agent that has ended its turn has not stopped: the item stays In Progress, is
  not the human's turn, and `agent_status` in `standup --json` is `working`. That lasts until a
  minute after the command has ended or its process was killed, and for `[agent_tests] max_mins`
  at most (60 minutes by default, 1 to 1440). The same setting counts on the machine that runs
  the command, and for the tests of a reviewer and a finalizer.
- It prints nothing of its own, and the input, the output and the exit code are those of the
  command. After `--`, settings such as `NAME=value` can come before the command; write other
  shell syntax as `-- sh -c '...'`.
- The command also runs if the board cannot take it down: there is no such board or item, the item
  is neither In Progress nor Blocked, or the database cannot be written. Nothing says so, and the
  agent counts as stopped when it ends its turn, as it does without `item test`.
- It says nothing about a reviewer or a finalizer. These have [commands](#reviewer-tests)
  [of their own](#finalizer-tests).

If the agent of an item is on another [machine](#machines), that machine says how it is, and
`sync` on the main machine never changes the item. `standup` and the other commands show what
was said last. A change that `sync --watch` reports of it has the name of the machine as
`machine`, a field that others lack, and the text says `(agent blocked on mini)`.

When `[backup] dir` is configured, `sync` (and the TUI on startup) writes a
timestamped full-board backup once the interval elapses, keeping the newest
`keep` files. A file that ends in `.tmp` there is not finished: do not restore from it.

The last step of every `sync` is the Facilitator, on boards that have it on: it may
notify the human and record `escalated` events, also about a Reviewer or Finalizer that
is waiting for approval. It also reports a [machine](#machines) that has been offline for 30
minutes while items are In Progress or Blocked on it, once and without an event, and says how
others can go on with them. With
`--json` its lines go to stderr.
A sync only judges agents of the Herdr session it runs in; items whose agent was
started in another session stay as they are. A Reviewer or Finalizer belongs to the
session it was started from, which can be another one than that of the item. Outside
Herdr that is the default session, or the one that `HERDR_SESSION` names.

The same goes for everything else that acts on Herdr: ids of another session are those of
somebody else here. Moves, `item finalize finish`, `item unlink`, `item archive`,
`item transfer`, `sprint close` and `sprint cancel` succeed, but leave the tab of such an
item open and write no badges. A warning on stderr says where it is, also with `--json`:
`the tab of S-1 stays open in the Herdr session work`. With a Finalizer, the move to Done
gives it right away and `item finalize finish --json` has it in `warnings`. `item start`
and `item rework` begin with a new agent in this session and give the same warning. When
Automatic Review accepts or returns such an item, nobody may see what it prints, so the
history has the warning too, as a `tab_left_open` event (`item show --json` → `.events`).
Once the other session has ended, nothing is open there any more, so there is neither a
warning nor an event, and a sync in any session looks after its items. It starts the checks
and the next step of an Automatic Review at once. After nobody could reach that session for
about two minutes, its agents count as exited: `sync` reports `In Progress -> Review (agent
gone)`, `review aborted (reviewer exited)` or `finalize aborted (finalizer exited)`, as for
an agent of its own session. A block by the human stays.

When the board ends an agent (`item take-back`, `item move KEY cancelled`, Done, the tab of a
Reviewer or Finalizer that closes), the programs that it has left running in the background end a
few seconds later, in a process of their own that no command waits for. The history gets a
`leftovers_ended` event with their names and numbers, such as `ended what an agent had left
running: node (1), yes (32)`, and a `leftovers_kept` event with the names and process ids of those
that cannot be ended or may be the human's. Do not end the latter: the human decides. A program
that has to outlive the item has to be started by the human. Nothing ends while the item is in
Review.

`--watch` polls on an interval (default 10s, minimum 1s; a shorter interval is refused) and is meant for a human who
wants to see what happens; with `--json` it prints one NDJSON array per
change-bearing poll and stays quiet while idle. Each poll reports every change
that agents caused since the previous one, including those the event hook or the
TUI applied first. `--capture` records recent agent output for every item whose
status changed (`agent_output` event, 2 KB cap). It ends when nobody reads its output any
more, also while idle, and with exit status 1 once its board is deleted; with `--all-boards`
it goes on with the others. Agents should not run `--watch` and should not poll `sync` in a loop.

With `notifications.enabled`, the human gets a desktop notification when an item needs
them: it was approved, one of its agents is blocked or stopped, Automatic Review stopped, or the
merge failed and the item is not returned for it; and when it was reported, if Automatic
Review is off. Whichever command or sync finds out first sends it, once. `sync --notify`
does the same without that setting.
A failed notification is only a warning on stderr; the next sync sends it if your command
could not, so do not repeat the command.

### `hub`

The hub is a service of the user through which their computers know of each other; see
[Several machines](https://github.com/maybewaityou/herdr-scrum/blob/main/docs/machines.md).
Without a connection `hub status --json` is `{"connected": false}`. Otherwise it asks the hub
and returns:

- `url`, `machine` (the name of this computer) and `can_invite` (whether it is the first
  machine, which alone can use `invite` and `revoke`).
- `machines`: `name`, `alias` (what the boards of this computer show for the machine, or `null`;
  only for display, commands and JSON keep `name`), `this_computer`, `platform`, `program_version`,
  `last_seen_at`, `state` (`online`, `offline`, `never_connected`, or `unknown` while the hub
  does not answer), what [`[machines]`](#machines) in the `config.toml` of this computer says,
  which is `priority`
  (1 to 5), `assign` (`false` if the machine gets no new items), `max_difficulty` (the hardest
  that it takes, `null` for all), `hand_over_after_mins` (or `null`) and `may_change` (whether it
  may ask for changes to the boards of this computer; always `false` for this computer itself, which
  needs no permission), `away` (`null`, or since
  when the user has [sent it away](#machines) as `since`, with `keep` if it finishes what it has),
  `back_since` (`null`, or since when it is online again without the queue choosing it yet, which
  takes five minutes for a machine with `hand_over_after_mins`),
  and `without_live_connection_since`: since when another machine that is online has had no live
  connection. That is `null` until it has lasted for 2 minutes, and if the hub does not say. Such
  a machine is up to a minute late, and items that are started there begin later. It is not an
  error; tell the user that `herdr-scrum watch install` on that machine helps.
- `problem`: `null`, or `kind` and `message`. The kinds are `unreachable`, `timed_out`,
  `unavailable` and `too_many_requests`, which may be over soon; `revoked`, after which this
  computer stops asking by itself until a new connection code is set with `hub connect`;
  `protocol_unsupported`, after which it stops asking by itself, and another build of
  herdr-scrum with another protocol version tries again; and `certificate`, `not_a_hub` and
  `refused`, after which it stops asking by itself as well, until `hub connect` or `hub status`
  makes it try again, or an updated herdr-scrum tries once more; if the hub still refuses, it
  stays stopped until the next update. The command succeeds all the same.
- `listed_at`: when the list of the machines was received.
- `live_connection`: `state` (`connected`, `disconnected`, or `off` if the process does not
  run), `since`, and `last_problem` (`null`, or `at` and `message`), which may be over.
- `messages`: what this computer and the others tell each other: `unsent` (how many messages
  the hub does not have yet), `oldest_unsent_at` (or `null`) and `last_problem` (`null`, or
  `at` and `message`), which may be over. They are sent again by themselves.
- `progress_not_sent` and `progress_not_saved`: a text for each item whose
  [unfinished work](#machines) could not go to its main machine, or could not be saved on this
  one. Often a file is too large that does not belong into the repository. The rest of the work
  on the item is not affected.
- `clock_ahead_seconds`: how far the clock of this computer is ahead, only if the difference
  is more than 5 minutes; otherwise `null`.
- `shared_boards`: the boards that this computer shares, each with `board` (its slug),
  `last_copy_at` (when the hub last got a copy, or `null`) and `problem` (`message` and `at`,
  or `null`): why the last copy did not get through. This computer tries again by itself.
  `base_branch` says how far the [Base Branch](#hub-follow) is on the machines that have joined
  the board, and is `null` if none has.
- `joined_boards`: the boards of other machines that this computer shows, each with `board`
  (its slug), `main_machine`, `as_of` (from when the copy here is, or `null`) and `problem`
  (a text or `null`): why there is no newer one. `base_branch` says how far the [Base
  Branch](#hub-follow) is here, and is `null` until the main machine has sent it.

`boards share` needs a connection and a repository that has a commit and is not a shallow
clone. The hub only gets a copy while another machine has the board open or has just read it with
a command. No command on this computer waits for that, so do not wait for a copy either.

`boards join` runs in a clone of the repository on another machine and finds the board by the
first commit. It fails in another repository, in a shallow clone (`git fetch --unshallow`
helps), if the hub reports a slug that is not lowercase letters, digits and single hyphens in
between, and if the repository already has items on this computer; what to do with those is for
the user to decide. It waits up to 75 seconds for the first copy, and succeeds with a warning if
none comes. `--json` prints the fields of `joined_boards`; that of `boards leave` has `board` and
`was_joined`.

A joined board is read-only for every command, also where its main machine lets the user change it
with the keys of the board. Commands that read it, and `boards`, get the newest copy first, also
with `--json`. Each waits until the main machine has confirmed that copy, about 2 seconds and never
more than 3, so read several items with one `item list --sprint current` rather than with many commands. On stderr
they print a `note:` with one of these:

- `up to date: nothing has changed there since TIME`: you see every change on the main machine from
  before the command.
- `only as of TIME`, followed by a `warning:` that says why there may be newer changes, such as
  `mac has been offline for 5m` or that the hub cannot be reached. The command still succeeds. If
  it says that the main machine may be busy, run the command again when that matters.

`boards` has no note: it says `up to date` or `only as of TIME` for each of these boards, and
prints the warning. Commands that change something fail and name the main machine.

The main machine can dispatch items of such a board to this computer, which starts their agents by
itself. If you are one of them, use the commands of your brief as always, in your worktree: `item
show`, `item check`, `item block`, `item unblock` and `item move KEY review` work on your item as
this computer has it. From anywhere else, `item show` prints the copy. Any other change fails, also
for you. `sync`, `watch run` and the event hook only follow these agents, and leave everything else
of the board to the main machine.

No output has the token or the key. They are in `hub.json` in the state directory: do not
read or copy that file.

#### `hub machine`

`hub machine NAME` prints the alias and the colour of a machine, and with `--alias TEXT`,
`--clear-alias`, `--color COLOR` or `--clear-color` changes them first. Change them only when the user
asks for it. `NAME` is the real name, not an alias; for any other the error lists the names there are.

- It writes only these two settings of `[machines.NAME]` in `config.toml`, and everything else in the
  file stays as it is, so use this and do not edit the file for it. An open board shows the change at
  its next refresh.
- A wrong or taken alias, a wrong colour, and a `config.toml` that has a mistake already are refused
  with the reason, and nothing is written. Tell the user about such a mistake; do not correct it
  yourself.
- `--json` has `name`, `alias` and `color` (each `null` if it is not set), `changed` (whether this
  command has changed anything) and `main_machine`. That is `null` where these settings are decided,
  and otherwise the name of the main machine of the joined board that you look at: its values are
  shown, and a change is refused. Ask the user to run the command there; do not try another way.

#### `hub follow`

New commits on the Base Branch of the main machine go to every machine that has joined the
board, by themselves and within seconds or minutes. The branch there is fast-forwarded if that
takes nothing away from the user. Otherwise it stays as it is, and the commits are at
`hub/BRANCH` (`refs/remotes/hub/BRANCH`). Do not reset the branch or discard changes to make it
follow; tell the user the reason. It can name uncommitted changes that `git status` does not show,
or files that are left from a failed attempt, with the `git stash` command that puts them aside.
If it names a process that has been at it for minutes, that one may be waiting for a merge: tell the
user, and do not kill it by yourself.

Only `hub status --json` has `base_branch`; other commands that print the fields of a shared or
joined board leave it out.

On the main machine, `base_branch` in `shared_boards` has `branch`, `commit` (where it is
there), `problem` (a text or `null`: why there is no branch to send) and `machines`, each with
`machine`, `behind` (how many commits of the branch here it lacks, or `null` when that cannot be
told), `has_arrived` (whether it has them all, wherever its branch is), `state`, and
`not_followed` (`null`, or why its branch did not follow):

- `up_to_date` or `behind`;
- `own_commits`: it has commits that are not here; `behind` is a number when its `has` named an
  older commit that is here, and `null` for an older Machine that does not say why;
- `rewritten`: it has commits that the branch here does not contain any more.

`not_followed` has `branch`, `code`, `reason` (what the Machine said, which may name paths and
files there) and `advice` (what to do there, in English). The codes are `not_arrived`,
`no_branch`, `unfinished`, `own_commits`, `rewritten`, `uncommitted_changes`,
`untracked_files`, `half_written`, `write_failed`, `git_too_old`, `busy` and `failed`; a newer
Machine may send another one, and its `reason` is then the text to show. `hub status` prints the
same for each Machine, and `M` on the board shows it in the board's language. An older Machine
sends no `not_followed` and gets the old text, which points to `hub status` on that Machine.

On the other machine, `base_branch` in `joined_boards` has `branch`, `commit` (where it is on
the main machine), `state`, `behind`, `reason` (why the branch stays as it is, or `null`) and
`problem` (what went wrong the last time, or which process has been at it for more than 3 minutes,
or `null`). `state` can be `not_arrived` as well: the
commits are not here yet, and `behind` is `null`. That Machine sends `has` whenever these
commits or the reason change, and the main machine keeps only the newest one and shows it as
above.

### `watch`

`watch install` has launchd (macOS) or a systemd user timer (Linux) run `watch run`
every minute: one sync of every board, with the Facilitator, that prints only what is
new. It changes the user's system, so do not install or remove it unless the user asks.
Plugin updates move it to the new version. It uses the `PATH` and the Herdr session of
the shell that installs it. If this computer is connected to a [hub](#hub), it also installs
the live connection, `hub run`: a process that is kept running, so that what happens on
other machines arrives within seconds instead of a minute. `hub connect` adds it to a timer that
is installed already.

`watch status --json` returns `scheduler`, `installed`, `problem` (`null` while it
works), `last_run` (`at`, `result`: `ok`, `herdr_not_running` or `failed`,
`error`, and `hub_error` if the [hub](#hub) could not be asked), `program`, `unit` and `log`.
With a hub there is `live_connection` as well: `installed`, `problem`, `running`, `unit` and
`log`. `doctor` prints the same in one line each, and warns when the Facilitator is on for a
board but nothing runs it.

### `config list`

It only reads, creates neither a file nor a database, and opens the database only for `--board`.
Without `--board`, the values are those for all boards. They are the settings of this computer, also
for a board of another machine: what an item brings along from there is in its task brief. A joined
board's section may be under its slug on this computer or the one it has on its main machine, the
one here first; `source` names the section that it read. The text is in the language of the user's
board, so use `--json`, whose fields are the same in every language:

- `config`: the path of `config.toml`; `exists`: whether it is there; `board`: the slug on this
  computer of the board that `--board` names, or `null`.
- `error`: `null`, or `line` (can be `null`) and `message` if the file cannot be read. Then each
  `value` and `source` is `null`, only the defaults are known, and the command fails after it has
  printed them. Tell the user; do not correct their file unasked.
- `settings`: for each one
  - `name`, such as `[review] auto_done`. `NAME` takes that form or `review.auto_done`.
  - `value`: what counts now, `null` for nothing; `source`: `default`, `config.toml` or
    `[boards.SLUG]`; `written`: what the file has if something else counts, such as a number that is
    too large, otherwise `null`.
  - `default`; `default_text` and `values` (what can be written) in words; `description`.
  - `entries`: for a name that the user chooses, as in `[machines.<name>] alias`, what is set, each
    with `name`, `value`, `source`, `written` and `default`. Such a setting has no `value` and no
    `source` itself. `[boards.<slug>]` has all that single boards set, and `[keys] <action>` every
    action with its key.

`config list machines.mini` has every setting of that one machine, and `config list boards.demo` what
that board sets itself. A `NAME` that is no setting, or for which nothing is set, fails.

## Configuration relevant to agents

`config list` has [all
settings](https://github.com/maybewaityou/herdr-scrum/blob/main/docs/configuration.md#all-settings),
which are also in the documentation for the user.

```toml
default_board = "demo"        # board used when --board is omitted
default_sprint_days = 14
default_agent_kind = "claude"
workspace_mode = "shared"     # shared | per-item | worktree
agent_language = "en"         # briefs and agent replies: en | zh | any language name

[agent_args]
claude = ["--dangerously-skip-permissions"]

[extra_agent_args.claude]     # after those of agent_args; each one can be left out
easy = ["--effort", "medium"] # by the difficulty of the item; without one it counts as medium
medium = ["--effort", "high"]
hard = ["--effort", "xhigh"]
review = ["--effort", "high"] # for a Reviewer, whatever the difficulty
finalize = ["--effort", "medium"] # for a Finalizer, whatever the difficulty

[wip_limits]
in_progress = 3           # on each machine
review = 5                # on the whole board

[wip_limits.machines]
mini = 2                  # instead of in_progress, on this machine

[machines.vps]
priority = 5              # 1 (first) to 5 (last), 3 by default
max_difficulty = "medium" # the hardest items that it takes: easy | medium | hard; all by default
assign = false            # this machine gets no new items
# may_change = true       # it may ask this computer to accept, move and edit items; only the user
                          # sets this
# alias = "VPS 主机"      # only what the board shows; commands still use vps. Set it on the
                          # main machine: joined boards show what is set there
# color = "violet"        # on the board: one of the 16 names under Machines, or "#rrggbb";
                          # set on the main machine, like alias

[backup]
dir = "/path/to/backups"
interval_hours = 24
keep = 7

[agent_tests]
max_mins = 60             # how long a test counts, in minutes (1 to 1440)

[notifications]
enabled = true            # when an item needs the human
command = "my-notifier"   # optional; defaults to osascript/notify-send

[start]
# prompt_template = "Working on {key}: {title}\n\n{description}"
# prompt_template_file = "/absolute/path/to/brief.md"

[review]
auto = false              # true: check, review and return reported items (Automatic Review)
max_rework = 2            # how often in a row it may return an item
auto_done = false         # true: accept approved items without the human (Automatic Acceptance)

[boards.demo]                 # overrides for one board, by slug
workspace_mode = "worktree"

[boards.demo.worktree]
base_branch = "develop"
setup = "pnpm install"        # runs in the worktree before every agent start
setup_timeout_secs = 600      # default; also limits copying .worktreeinclude files
```

A board can override `workspace_mode` and the sections `worktree`, `review`,
`finalize`, `facilitator`, `dod` and `dor`. The first four sections are merged
field by field over the global ones; `dod` and `dor` replace them, except for
`[dod] max_running`, which is always the global one. An empty
string means the default, so `agent = ""` in `[boards.<slug>.finalize]` turns the
finalize gate off for that board, and `setup = ""` its worktree setup. `doctor` warns about slugs without a board.

`sprint_planner` configures the TUI requirements chat; agents do not need it.

`agent_language` selects the language of the briefs sent by `item start`,
`item review start`, and the finalize gate, and asks the agent to narrate,
write `--note` text, and summarize in that language. `en` (default) and `zh`
are built in; any other value keeps the English brief and adds an instruction
to answer in that language. `[ui] locale` is separate and only localizes the
TUI.

## Troubleshooting

| Symptom | Cause / fix |
|---|---|
| `herdr-scrum: command not found` | Build with `cargo build --release` or install the Herdr plugin; set `HERDR_SCRUM_BIN` to the binary path. |
| `board not found: X` | Run `boards --json` and use an existing `slug` or `id`. |
| `transition error: cannot move ...` | Use the legal path; a backlog item needs `ready` before `in-progress`. |
| `<key> is being worked on at NAME, so its checks run there` | Its agent on that machine runs them, and the results come with its report. Do not run them here instead. |
| `the report of <key> from NAME has to wait: ...` | It is tried again by itself. Correct the cause if you can, then run `item take-in <key>`; otherwise tell the user. |
| `board X can only be changed on its main machine NAME` | This computer only shows the board. Tell the user to make the change on that machine. |
| `...; here, only the agent of <key> changes that item, from its pane or its worktree` | The item was dispatched to this computer. If you are its agent, run the command in your worktree. Otherwise leave the item alone. |
| `no active sprint` / `sprint` is `null` | There is no active sprint; use the backlog or ask the user to start one. |
| `plan` fails with `<sprint> is active` | Close it first; starting and closing are human decisions. |
| Board appears empty in a worktree | The worktree resolved to its own board; use the main checkout or `--board <slug>`. |
| `Error: ...` on stderr | The command failed; stdout stays clean for JSON consumers. |
| `the command did its work, but its output is incomplete` | The output could not be written, for example because the disk is full. Do not run the command again; look at the result with `item show KEY` or `item list --sprint current`. |
| `the database was not upgraded from schema ...` | The backup before the upgrade failed, so nothing was changed. Report the reason to the user; do not move or delete files in the state directory. |
| `doctor` warns that nothing runs the Facilitator | Tell the user, who can run `herdr-scrum watch install`; do not start a `sync --watch` for it. |
| `doctor` warns that the directory of a board no longer exists | If the repository was moved, run `item list --sprint current` in its new place; otherwise tell the user, who may want to archive or delete the board. |
| `doctor` warns that something in `[keys]` has no effect | The board ignores that entry, and everything else in the file counts. Tell the user; change their keys only when they ask. |
| `doctor` warns that `fallback_agent` has no effect, or that the quota is not known | Tell the user. Unless a recorded shortage has not been renewed yet, reviews go on with the configured `agent`. |
| `doctor` warns that Git is too old | Tell the user to update Git. Until then, the [Base Branch](#hub-follow) of a board from another machine may not follow. |
| `doctor` reports a Herdr problem | Report it to the user; do not try to repair the database. |
