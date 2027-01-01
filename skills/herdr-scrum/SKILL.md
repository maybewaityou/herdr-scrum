---
name: herdr-scrum
description: Drive a herdr-scrum board through its CLI. Inspect the active sprint, preview and create a sprint from a plan or requirements document, split requirements into items for one or several machines and queue them all after one confirmation, create or claim work items, move them from Ready to In Progress to Review, report blockers, and generate standup reports. Use when the user mentions the Scrum board, sprint, backlog, standup, requirements-to-sprint, or asks to file, claim, block, review, or update a work item (Scrum 看板、冲刺、站会、工作项、需求文档转冲刺、拆分需求、分配机器、排队启动).
---

# herdr-scrum

herdr-scrum is a local, personal Scrum board for agent work. The board lives in
a SQLite database owned by the Herdr plugin. Read and write it only through the
`herdr-scrum` CLI; never open or edit the database, and never edit the plugin's
files directly.

The CLI is built for agents: read and write commands accept `--json`, print
machine-readable output on stdout, and exit non-zero with the error on stderr.

## Run the CLI

This skill ships a wrapper that finds the binary:

```bash
sh scripts/scrum.sh item list --json
```

`scripts/scrum.sh` is relative to this `SKILL.md`. It resolves, in order:
`$HERDR_SCRUM_BIN`, an optional `.herdr-scrum-bin` record, `herdr-scrum` on
`PATH`, the repo checkout's `target/release/herdr-scrum`, and Herdr plugin
installations. If it fails, ask the user to run
`cargo build --release` in the plugin checkout or install the Herdr plugin;
then set `HERDR_SCRUM_BIN` to the binary path.

The examples below write `herdr-scrum`; use the wrapper when the binary is not
on `PATH`.

## Read before you write

```bash
herdr-scrum boards --json
herdr-scrum sprint current --json
herdr-scrum item list --json
herdr-scrum item list --sprint current --status ready --json
herdr-scrum item show S-12 --json
```

- `item list --json` returns every item with `key`, `title`, `status`,
  `priority`, `points`, `sprint_id`, `machine`, `queued_start` and link fields, a
  `difficulty` if somebody has set it, a `dispatch` if it is at another machine, and
  `steps` (`{"done": 2, "total": 5}`) if its agent has said how far it is.
- `item show --json` returns `{ "item": ..., "events": [...] }`; events carry
  block/unblock notes and the full status history.
- `sprint current --json` returns `{ "sprint": ..., "items": [...],
  "last_sprint": ... }`, with the items as in `item list --json`. `sprint` is `null` when no
  sprint is active.

## Choose the board

Without `--board`, the CLI uses the board of the current git repository, by its
path, and creates one the first time something is changed there; reading does not.
Use `boards --json` to see each board's `slug` and `repo_root`. The slug can differ
from the folder name: a second repository called `api` has the board `api-2`. It also
says how each board stands: the active `sprint` with its `progress` and `days_left`,
`in_progress`, `blocked`, and in `your_turn` how many items wait for the human.

- `--board` is a **global** flag and must come before the subcommand:
  `herdr-scrum --board demo item list --json`.
- In a linked git worktree the CLI uses the board of the main checkout, unless
  the worktree has a board of its own from an earlier version. When unsure, pin
  `--board <slug>`.
- If `default_board` is configured, it wins when `--board` is omitted.

## Rules

1. **Done belongs to the human.** Finish work by moving it to `review`, never
   `done`. Move to `done` only when the user explicitly says they verified or
   accepted the item. The state machine rejects `in-progress → done`. Where the
   board has `review.auto_done`, it accepts by itself what a Reviewer has approved;
   you still do not.
   The one exception is the **reviewer role**: if your brief says you are the
   independent reviewer, record a verdict with `item review finish` using the
   token from that brief. Do not move the item to `done` yourself, even if the
   board enables `review.auto_done`: the board then accepts what you approve.
   The **finalizer role** is similar: merge and test only as instructed by its
   brief, then call `item finalize finish` (or `item finalize fail`). Never move
   the item to `done` directly.
2. **Do not run `item start`.** It creates a Herdr tab and starts another
   coding agent for the item; you are already that agent. Claim work with
   `item move ... in-progress`. The same applies to `item review start`,
   `item finalize start` and `item rework`: they spawn or instruct another agent,
   so run them only when the user explicitly asks. If the user asks you to start several items, pass all
   keys to one `item start S-1 S-2`; the agents start in parallel. `--queue` has those that
   cannot start yet start by themselves later. It is as much the user's decision: never queue
   an item, or take one out with `item unqueue`, on your own. An item whose `queued_start` in
   `item list --json`, `sprint current --json` or `item show --json` is not `null` is spoken
   for, so do not claim it; `item list --ready` leaves such items out. The same goes for an
   item with a `machine` other than this computer: it is to be done there, and `item start`
   would start an agent there. If a command
   says that the new agent is Waiting for Approval, tell the user and wait: only they
   may answer it, for example whether to trust a repository.
3. **Respect the state machine.** Legal moves:
   - `backlog → ready`, `ready → in-progress`
   - `in-progress → review`, `review → done`
   - `in-progress ↔ blocked`, `review ↔ blocked`
   - `in-progress → ready` (return to the queue)
   - `review → in-progress` (Rework; see `item rework` below)
   - `done → in-progress` (reopen)
   - `backlog|ready|in-progress|blocked|review → cancelled`
   - `cancelled → backlog` (reopen)

   A backlog item must reach `ready` before `in-progress`.
4. **Blockers go through `item block`.** It records `--reason` in the item's
   event history. Clear it with `item unblock --note`. Do not use
   `item move ... blocked`, which records no reason.
5. **Never start, schedule, edit or close a sprint on your own.** These are
   human decisions. Read the active sprint freely; run `sprint start`,
   `sprint schedule`, `sprint edit`, `sprint close`, or `plan` without
   `--dry-run` only when the user explicitly asks. Always show a
   `plan --dry-run` preview before creating anything.
6. **Search before creating.** List items and compare titles; do not file
   duplicates.
7. **Stay non-interactive.** Never run the `board` TUI, `item start`, or an
   `item edit` without flags (it opens `$EDITOR` and hangs).
8. **Check the exit status.** JSON goes to stdout only; errors go to stderr
   prefixed with `Error:`. Report failures instead of guessing. Cutting the
   output off, as with `| head`, does not stop a command, but the pipe hides its
   exit status. Look at the result instead of running the command again.
9. **Do not hand-edit links or drive other agents.** `item link`,
   `item unlink`, and `item prompt` are for the human and the Herdr workflow;
   leave them alone unless the user explicitly asks you to relay a message. If
   `item prompt` answers `sent to MACHINE`, the agent gets it there later; do not
   send it again.
   `item focus` switches what the user sees in Herdr; run it only when asked to.
10. **Respect dependencies.** `item move ... in-progress` fails while a blocker
    is open. Pick work with `item list --ready --json`. Do not pass `--force`
    unless the user explicitly asks.
11. **Keep the hierarchy sane.** Use `--parent` / `--clear-parent` only when
    the user asks; the CLI rejects self-parenting and cycles.
12. **Cross-board transfers are human decisions.** Do not run
    `item transfer` unless the user asks; a move archives the source item.
13. **Archiving is a human decision.** Do not run `item archive`,
    `item unarchive`, `boards archive`, or `boards unarchive` unless the user
    asks. Archiving hides work, releases managed tabs, and clears the link.
    The same goes for `boards delete`, which deletes a board with all its data:
    run it only when the user asks for that board to be deleted, and pass
    `--with-backups` only when they want the backups gone too.
14. **Holding a Sprint Review or Retrospective is up to the human.** Run
    `retro write` or `sprint review` without `--print` only when the user asks.
    You may print a draft with `retro write --draft --json`, but the user edits
    it and chooses which actions enter the Product Backlog.
15. **What becomes of a follow-up is up to the human.** Leave follow-ups with
    `--follow-up` when you report or approve (see below), and read them with
    `follow-up list`. Run `follow-up file` or `follow-up dismiss` only when the user
    asks, and do not create an item for a follow-up yourself.

16. **The machine of an item is up to the human.** You may propose machines when you
    split requirements into items. Pass `--machine` or `--clear-machine`, or write `machine`
    into a plan, only with names that the user has given you or that `item list --json`
    shows. Do not cancel an assignment to start or claim the item here. `item start --on NAME`
    assigns the item to that machine and starts an agent on it, so run it only when the user
    asks for that. The item then stays Ready with a `dispatch` in `item show --json` until its
    agent is at work there: do not claim it, start it again or take it elsewhere.
    Run `item take-back` only when the user asks as well: it stops the agent that works on the
    item on another machine. `saved_progress` in `item show --json` says how far that work is
    saved here; what has come since may only be there.

17. **The connection to the hub is up to the human.** `hub status --json` says which machines
    there are, which are online and which one this computer is; use it to propose machines.
    Run `hub away NAME`, which hands the unfinished items of a machine over to others, and `hub back
    NAME` only when the user says that the machine leaves or is back. For the computer that you
    are on, leave out the name if it has joined the board of another one. `hub away` then waits for
    two minutes at most: tell the user whether it `can be disconnected now`, and if not, which
    items are not handed over and what the command says about each.
    Run `hub connect`, `hub invite`, `hub revoke` and `hub disconnect` only when the user asks
    (they are refused while items are at another machine: report which, and take none back),
    and never `hub run`, which launchd or systemd runs. Run `boards share`, `boards unshare`,
    `boards join` and `boards leave` only when the user asks as well: sharing gives everything
    on the board to the hub, where whoever runs it can read it, and the commits of the Base
    Branch as well once another machine has joined.
    On a computer that has joined the board of another machine, commands that change something
    fail with `board X can only be changed on its main machine NAME`. Tell the user; do not run
    `boards leave` or use another board to get around it. Commands that only read get the newest
    copy first and work as always. Their `note:` on stderr says `up to date`, or `only as of`
    with the reason in a `warning:`; then say so if you report what they show.
    If you were started there on an item of that board, the commands of your brief work in your
    worktree as always: `item show`, `item check`, `item block`, `item unblock` and `item move
    KEY review`.
    The Base Branch there follows the main machine by itself. If it does not, `hub follow` says
    why. Leave it to the user to commit, discard or reset something for that.
    A connection code is a key: do not write it into an item, a report or a file, and do not
    run `hub invite` where its output is recorded, but have the user run it.

## Workflows

### Pick the next item

```bash
herdr-scrum sprint current --json
herdr-scrum item list --ready --json
```

`--ready` lists the Ready items that you may claim: their blockers are all
finished, and they are neither in the start queue nor assigned to another machine.
`--status ready` lists those too. Narrow further with `--kind`, `--label`,
`--priority`, `--text` and `--limit`. Use `--status in-progress` for work already claimed (possibly by
another agent), and `--status blocked` for runtime blockers. An item with a `waiting` field is
blocked only until the human has answered the agent that it names; its review goes on after that,
so leave it alone. When the user names a specific
item, prefer its key (`S-12`) over the title.

### Claim an item

```bash
herdr-scrum item move S-12 ready          # only when it is in the backlog
herdr-scrum item move S-12 in-progress
```

If the scope changes while you work, update the item instead of filing a new
one:

```bash
herdr-scrum item edit S-12 --points 5 \
  --desc "What changed and why" \
  --accept "How to verify it" \
  --label backend --json
```

Pass at least one field flag to `item edit`.

### File new work

```bash
herdr-scrum item new "Fix login timeout" \
  --kind bug --priority 1 --points 3 --difficulty medium \
  --desc "Repro: login after 30s idle fails" \
  --accept "Login succeeds after 30s idle" \
  --label auth --json
```

- `--kind`: `story` (something new for users; also `feature`), `bug` (something that does not
  work; also `fix`), `infra` (tools, CI, builds, deployment), `task` (default, none of the
  others), `spike` (an investigation) or `improvement` (how the team works). The board shows
  it on the card, as `feature`, `fix`, `infra`, `task`, `spike` or `improve`.
- `--priority`: 1 (highest) to 5 (lowest).
- `--difficulty`: `easy`, `medium` or `hard`, see [below](#judge-the-difficulty).
- `--desc` / `--accept` also accept `--description` / `--acceptance`. Both can
  have several lines and start with `-`.
- By default a new item joins the active sprint when one exists and otherwise
  stays in the backlog. Force it with `--sprint current` or `--sprint backlog`.

Write a concrete description (how to reproduce or why it matters) and testable
acceptance criteria; both show up in the board and in exports. Give each criterion
its own list item (`- ...`), because a reviewer judges every list item separately:

```bash
herdr-scrum item new "Retry failed uploads" --json --accept "- a failed upload is retried 3 times
- the user sees when all retries failed"
```

### Judge the difficulty

Give every item that you write a difficulty, in a plan as well as with `item new`. It says how
hard the item is to get right, while the points say how much work it is: a long but obvious
change is easy, and a short one in concurrent code can be hard.

| `difficulty` | When |
|---|---|
| `easy` | one look tells how to change it |
| `medium` | the way to do it is clear, and it takes code and tests |
| `hard` | it has to be designed first, spans several modules, or involves concurrency, migrations or protocols |

An item without one counts as `medium`. It has no effect on points, capacity,
velocity or the order of the items.

### Create a sprint from a requirements document

Use this when the user already has a spec or requirements document (for
example one produced with `mattpocock/skills` or `superpowers`) and wants it on
the board. Do not create the items one by one; build a plan and let the CLI
create the sprint atomically.

1. Read the document and the current board state.
2. Check what was planned before. List saved specs and read a previous one
   before writing a new plan:

   ```bash
   herdr-scrum requirements list --json
   herdr-scrum requirements show sprint-2026-12-10 --json
   ```

   Also list the unsprinted backlog. If the document asks for something that
   already exists, put its key in `existing_key` instead of creating a
   duplicate:

   ```bash
   herdr-scrum item list --sprint backlog --json
   ```

3. Write a JSON plan to a file. Keep it to the work items one sprint can
   deliver, and [judge how hard](#judge-the-difficulty) each of them is. A reused item
   keeps its `difficulty` if you leave it out:

   ```json
   {
     "goal": "one sentence sprint goal",
     "days": 14,
     "items": [
       {
         "title": "short imperative title",
         "kind": "story",
         "priority": 1,
         "points": 3,
         "difficulty": "medium",
         "labels": ["area"],
         "description": "what to do",
         "acceptance": "- how to verify it\n- one list item per criterion"
       }
     ]
   }
   ```

4. Preview it. `--doc` attaches the requirements document:

   ```bash
   herdr-scrum plan --from plan.json \
     --doc docs/requirements/my-feature.md \
     --dry-run --json
   ```

5. Show the user the sprint goal, timebox, items with their points and difficulty, and the
   total points. Nothing has been written yet.
6. Only after the user explicitly approves, run the same command without
   `--dry-run`:

   ```bash
   herdr-scrum plan --from plan.json \
     --doc docs/requirements/my-feature.md --json
   ```

Rules for `plan`:

- It starts the sprint and creates every item in one SQLite transaction. The
  requirements document is written to `docs/requirements/<sprint-name>.md`
  before the transaction.
- It fails when a sprint is already active. Ask the human to close it first.
- `--from -` reads the plan from stdin. `--name` defaults to
  `sprint-YYYY-MM-DD`; `--days` overrides the plan's `days`.
- Set an item's `existing_key` to reuse a backlog item (for example `"S-3"`);
  unknown keys abort the plan. `--mode append` adds the plan to the active
  sprint instead of creating a new one.
- If a plan changes the difficulty of a reused item so that it is too hard for
  its machine, it is still saved and warns: in the `--dry-run` preview, on
  stderr when applied, and in `warnings` with `--json`. Tell the user.
- Set an item's `machine` (for example `"mini"`) to assign it to one of the user's
  machines. Say so when you show the preview: such an item is started on that machine. With a
  hub, only the names in `hub status --json` are accepted.
- The plan's `requirements` field can carry the document inline instead of
  `--doc`; do not pass both.
- `--dry-run` writes nothing. Use it every time before applying.

### Split requirements and queue all the work

Use this when the user says what they want and leaves it to you to split that into items
and hand them out, on this computer or on several. They look at one table and confirm
once. After that the board starts each item by itself. If `boards --json` has `joined` for
the board, it can only be changed on its main machine: ask the user to go on there.

1. Look at what there is:

   ```bash
   herdr-scrum hub status --json
   herdr-scrum sprint current --json
   herdr-scrum item list --json
   herdr-scrum watch status --json
   herdr-scrum doctor                # has the path of config.toml
   ```

   - **Machines.** `machines` has the name and the `state` of each. Another machine can
     only get items of a board that is in `shared_boards` and that it has joined: those that
     have are in its `base_branch.machines`. With `"connected": false`, or if no machine has
     joined the board, everything is done on this computer: leave the machines out of the
     plan and the table. All other steps are the same.
   - **Room.** `[wip_limits]` in `config.toml` says how many items may be In Progress on a
     machine: `in_progress`, or its own number in `[wip_limits.machines]`. Without a limit,
     everything that waits for no other item starts at once. Count the items in
     `in_progress` by their `machine`, where `null` is this computer, and those in `ready`
     that have a `dispatch`: they are on their way to its `machine`. Items that have a
     `queued_start` already come before yours.
   - **Priorities.** If `[machines.NAME]` in `config.toml` has a `priority` for any machine, or
     `assign = false` for this computer, and the board is shared, the start queue chooses the
     machine of every item that has none: the first by `priority` that is online and has room.
     Then you need not propose machines.
   - **Difficulty limits.** `max_difficulty` of a machine in `hub status --json` is the hardest
     difficulty that it takes, and `null` means all. An item without a difficulty counts as
     medium. The commands refuse a machine for a harder item, and the queue passes it over. If this
     computer has one and the board is shared, the queue chooses another machine for each harder item
     that has none, also without priorities.
   - **Acceptance and merge.** An item only starts once everything it depends on is Done.
     That needs nobody if `auto` and `auto_done` under `[review]` are both on. Otherwise the
     user has to accept each of those items, or to start its review if only `auto_done` is on.
     Without `[finalize] agent` the board does not merge what is accepted: in `worktree` mode,
     and for every item of another machine, they have to merge its branch before they accept
     it, or the next one starts without that work. `[boards.<slug>]` can have its own values
     for all of these.
   - **Background timer.** If `installed` is `false`, an item can stay in the queue until
     somebody opens the board, and other machines take this computer for offline.

   Tell the user what is missing when you show the table. The settings, the timer and
   sharing the board are up to them.

2. Split the requirements:

   - The user can accept each item by itself: it has a result to look at or to test, and
     criteria that say how.
   - Each description is complete. The agent gets the item, not your conversation, so
     write down what was decided and what must not change.
   - Each item has a [difficulty](#judge-the-difficulty).
   - Items that are at work at the same time change different places, as far as possible.
     Otherwise the one that is merged later runs into conflicts.
   - An item depends on another only if it really needs its result, because it waits until
     the other one is Done and merged. That one has to be in your table, in the start queue
     or under way already, or the item waits forever.
   - With priorities, leave the machine of an item out of the plan, and write `any` in the table:
     the queue hands the items out, each to a machine that takes its difficulty. Give an item a
     machine only if the user has said where it is to be done, or if only that one has what it
     needs. For this computer that is its own name, because an item without a machine may go
     anywhere.
   - Without priorities, propose a machine for each item: one that is `online` and has room, or the
     one that has what the item needs. Only the user knows which tools are on which machine. Items
     for a machine that is `offline` wait until it is back; propose none for one that has
     `never_connected`, `"assign": false` or `away`: the user wants nothing new there, and the
     commands refuse it. Compare the difficulty of the item with the `max_difficulty` of the machine as
     well: propose one that takes it. If none does, say so below the table and let the user decide;
     do not call the item easier than it is. An item can depend on one that is done on another
     machine.
   - Decide for the user what is easy to change later, such as a file format, and say so
     below the table. Ask them before you show it only if the answer changes the split.

   Write a plan as in [the workflow above](#create-a-sprint-from-a-requirements-document),
   outside the repository, with the items in the order in which they should start. Check it
   with `--dry-run`, and with `--mode append` if a sprint is active. Leave out `--doc`, which
   saves a document in the repository, unless the user wants that.

3. Show the user one table with every item: what it is, its points, its difficulty, its
   acceptance criteria, what it depends on, its machine, and when it starts. Below the table, say

   - which sprint the items join and its goal, or the goal and the length of the new one;
   - what you have decided for them in the descriptions, such as a file format;
   - what starts at once after the confirmation, and in which order the rest follows;
   - what they have to do in between, such as accepting an item that others wait for.

   **Write nothing before the user confirms**: no item, no sprint, no machine, no file in
   the repository. **The user decides which machine does an item**, or has decided with the
   priorities that the queue chooses; you only propose one.
   "Yes, but 3 on `mac`" confirms the table with that change: put it into the plan, and
   check that with `--dry-run` again. If more changes than that, show the new table and wait
   again. A question is no confirmation.

4. After the confirmation, run `plan`, `item depend`, `item move --to ready` and
   `item start --queue`, in this order and for exactly what is in the table. This is the
   request of the user that the [rules](#rules) ask for, also for `item start`.

   - `plan --json` returns the new items with their keys in `items`, in the order of the
     plan, and those with an `existing_key` in `reused`. The queue has the order of the keys
     that you give to `item start`, so go by the table.
   - `item start` returns once the agents that can start now have started, which can take
     minutes. Raise the timeout of your tool.
   - If a command fails, do not go on with the next one. Tell the user what is on the board
     and what is missing. Do not use `--force`, and do not repeat a start that failed.
   - If the user says for items that are already on the board on which machine they are to be
     done, use `item start KEY --on NAME --queue`, for this computer with its own name. If they
     want any machine to do them although no priorities are set, use `--queue --anywhere`.

5. Say what has started and what the others wait for, then end your turn. Do not wait for
   the items, ask for their status again and again, or claim one. The board starts each as
   soon as what it depends on is Done and its machine has room, also if your session has
   ended.

**Example.** The user says on `mac`, the main machine: "Customers should be able to download
their orders as CSV, and get them by e-mail every month if they want that." The sprint
`sprint-2` is active, nothing is in progress, and the limit is 2. A finalizer and the
background timer are set up, and the user accepts the items. You show:

| # | Item | Points | Difficulty | Done when | Depends on | Machine | Starts |
|---|---|---|---|---|---|---|---|
| 1 | Write orders as CSV | 2 | medium | one line per order below a header; commas and quotes in names survive | – | `mac` | at once |
| 2 | Setting for the monthly e-mail | 1 | easy | it is off by default; a change is still there after a reload | – | `mini` | at once |
| 3 | Download button on the orders page | 1 | easy | the file has exactly the orders that the page shows | 1 | `mac` | after 1 |
| 4 | Send the CSV every month | 3 | hard | it goes out on the 1st, only with the setting on; a failed one is sent again | 1, 2 | `mini` | after 1 and 2 |

> The four items join `sprint-2`, whose goal is "Orders leave the shop". The CSV has number,
> date, name and total. If you confirm, 1 and 2 start at once, 3 as soon as you have accepted
> 1, and 4 as soon as you have accepted 1 and 2. A finalizer merges what you accept. Is that
> right, also the machines?

This is the plan, `/tmp/orders-csv.json`, which `plan --dry-run` has accepted before:

```json
{
  "items": [
    {
      "title": "Write orders as CSV", "points": 2, "difficulty": "medium", "machine": "mac",
      "description": "A function that turns a list of orders into CSV: number, date, name, total. The orders page and a monthly e-mail will use it. No new library.",
      "acceptance": "- one line per order below a header\n- commas and quotes in names survive"
    },
    {
      "title": "Setting for the monthly e-mail", "points": 1, "difficulty": "easy", "machine": "mini",
      "description": "A switch in the account settings: get my orders by e-mail every month. Only the setting, nothing is sent yet.",
      "acceptance": "- it is off by default\n- a change is still there after a reload"
    },
    {
      "title": "Download button on the orders page", "points": 1, "difficulty": "easy", "machine": "mac",
      "description": "Use the function that writes orders as CSV. The filter of the page applies.",
      "acceptance": "- the file has exactly the orders that the page shows"
    },
    {
      "title": "Send the CSV every month", "points": 3, "difficulty": "hard", "machine": "mini",
      "description": "Send the orders of the last month as CSV, with the function and the setting that exist for it.",
      "acceptance": "- it goes out on the 1st, only with the setting on\n- a failed one is sent again"
    }
  ]
}
```

After the user has said yes, these commands put everything on the board. The first one
returns the keys S-20 to S-23:

```bash
herdr-scrum plan --from /tmp/orders-csv.json --mode append --json
herdr-scrum item depend S-22 --on S-20 --json
herdr-scrum item depend S-23 --on S-20 --json
herdr-scrum item depend S-23 --on S-21 --json
herdr-scrum item move --to ready --key S-20 --key S-21 --key S-22 --key S-23 --json
herdr-scrum item start S-20 S-21 S-22 S-23 --queue --json
```

**Later**, when the user asks how it is going, look once and answer:

| Question | Where |
|---|---|
| How far is it? | `sprint current --json`: `status` and `machine` of each item |
| What does an item wait for? | its `queued_start`: `waits_for` are the items. `waits_for_merge` names branches that the user still has to merge, because the board has no Finalizer: tell them, and do not merge on your own. If neither is there, it waits for room, with `ahead` others before it, or `waits_until_online` says that its `machine` is offline, and `waits_until_back` that the user has sent it away. With `machine_choice`, the queue chooses the machine: `now` is the one it would be, and `waits_for` says what is missing if there is none |
| Is its agent about to start on another machine? | its `dispatch`, while `started_at` is `null` |
| Why has an item not started? | `item show KEY --json`: the last `queued_start_failed`, `dispatch_failed` or `start_failed` in `events` |
| Is a machine there? | `hub status --json` |
| Does something wait for the user? | `your_turn` in `boards --json` is how many; `y` on the board goes to each |

These stay with the user, also after they have confirmed the table:

- **Pushing.** The work gets as far as the Base Branch on the main machine. Push nothing
  until the user asks for it.
- **More items.** If something is missing, propose it in a new table. What becomes of the
  follow-ups is up to them as well.
- **What waits for them**: an item to accept, an agent with a question, a block, a start that
  failed. Say what it is about, but do not answer, accept or start it again for them.
- **Changes to what they confirmed**: `item unqueue`, `item take-back`, `hub away`, another
  machine, another order.

### Report your steps

If your brief asks for it, divide the work into 3 to 8 steps at the start and report `0/N`,
then again after each step, so that the user sees how far you are:

```bash
herdr-scrum item steps S-12 0/5
herdr-scrum item steps S-12 1/5   # after the first step
```

Run the command as your brief spells it out. The total may change on the way. It only works while
the item is In Progress, and every Rework begins without steps, so report them anew then. If the
command fails, leave it at that and go on with the work.

### Report and clear a blocker

```bash
herdr-scrum item block S-12 --reason "Need a staging API key" --json
# ... ask the human and wait; once you have the answer, before you continue ...
herdr-scrum item unblock S-12 --note "Key rotated; resumed" --json
```

The reason is visible in the details panel and in the standup report, so make
it specific and actionable.

### Finish work

Report the item as your last step, with a summary of what changed, which checks
passed and what the reviewer should look at:

```bash
herdr-scrum item move S-12 review --summary "Added a retry; cargo test passes" --json
herdr-scrum item move S-12 review --summary-file - --json <<'EOF'   # longer text
Added a retry for `upload`.
cargo test passes. Not covered: uploads over 1 GB.
EOF
```

Add `--follow-up "..."`, once for each, for what is worth handling later but does not
stand in the way of accepting the item, such as a known limitation or an improvement you
noticed:

```bash
herdr-scrum item move S-12 review --summary "Added a retry; cargo test passes" \
  --follow-up "Uploads above 1 GB are slow because the whole file is read" --json
```

The human decides later from that text alone whether it becomes an item, so make it
understandable by itself. Leave the option out if there is nothing. What the item itself
asks for is not a follow-up: do it, or say in the summary that it is missing.

This **Completion Report** is stored on the board and given to the reviewer. If
your brief spells the command out, run it as written: it names the board and the
right build. Do not move the item to `done`: the human accepts it from Review, or the
board does after a Reviewer's approval if it has `review.auto_done`.

Never just stop. An item whose agent stops without a report also lands in Review,
but marked as having no Completion Report. If you need an answer, use `item block`
first (see above). If the item is already in Review because you stopped to ask,
the same command adds the report.

Ending your turn until a command in the background is through does not count as stopping if you
run the command like this (`item check` does not need it):

```bash
herdr-scrum item test S-12 -- ./measure.sh
```

It has the output and the exit code of the command, and runs it even if the board cannot take it
down. After the command has ended you have a minute to go on, and the board waits for it for an
hour at most. Write shell syntax as `-- sh -c '...'`, and do not run anything like this that does
not end by itself, such as a server.

If your brief lists a **Definition of Done**, every entry must hold before you
move to Review. All its checks together keep the machine busy for minutes, so they run
**once per item**, at the end. In `worktree` mode:

1. While you work, run only the tests of what you change.
2. Commit. If your brief says so, merge the Base Branch as well (`git merge main`) and
   resolve conflicts. Do that once, before the checks.
3. Run `herdr-scrum item check S-12` once instead of the listed check commands. It runs
   them in the item's checkout and records the results for its commit. It stops at the
   first check that fails; the checks after it do not run (`--all` runs them all). Raise the
   timeout of your tool: a run that is stopped has no result. If it says `waiting for other
   checks on this computer: 2 ahead`, let it wait: a run that is stopped loses its place.
4. If it exits with an error, fix that, commit and run it again, without another merge.
   Merge the Base Branch once more in two cases only: the cause is already fixed there, or
   the item says that it waits for what another item brings. If it warns that the
   results do not count, commit and run it again as well. If the error says that the checks
   `have no result`, somebody has moved or reported the item meanwhile: do what it says
   instead. If it says that the item's branch `has no worktree here`, you have left that
   branch: go back to it. If it says that its worktree is on another branch or a detached
   HEAD, run the `git -C ... switch ...` command it gives. If a deleted worktree was created
   again and the warning says so, what was not committed is gone.
5. Once it passes without a warning, report right away. Do not merge and check again, even
   if the Base Branch has new commits by then: the Finalizer merges the newest ones and
   tests the result anyway, and a conflict is dealt with then.

In `shared` and `per-item` mode, run each listed check command yourself instead: without a
commit, a result cannot be recorded for later.

If the item was dispatched to this computer from the board's main machine, follow the steps for
`worktree` mode, whatever the mode is, and report with `--summary` in the same way. The report
is refused while something is not committed. It says `the Completion Report goes to NAME`: the
commits, the results of the checks and the follow-ups go there by themselves, also if the hub
cannot be reached at the moment, so do not push, copy or wait for anything. The item is
reviewed and merged there.

On the main machine, `item check S-12` fails with `S-12 is being worked on at NAME, so its
checks run there` until that report has arrived. Do not run the checks in the main checkout
instead: the work is not in it.

What has passed on your commit does not run again. On some boards the rest runs as soon as
you report: the command then prints `running the DoD checks in tab ...` or `the next sync
starts the DoD checks`. Either way your report is saved and you are done; do not wait for
them. On such a board a Reviewer follows by itself, and you get a message with the reason
if the item is returned to you.

After a Rework, a report without a new commit is not reviewed again; if you disagree with
the reason, say so with `item block`. If you are asked to fix a failed check, read
`item show S-12` (`check_failure` in `--json`), fix it, and go through the steps above
again.

In `worktree` mode, commit the work on the item's branch before moving it to
Review: the reviewer diff and the finalize merge only see commits, and
uncommitted changes trigger a warning on the move (but are not blocked). In
`shared` and `per-item` mode the reviewer reads the working tree and finalize
only cleans up, so a commit is optional; if you commit anyway, stage only this
item's files, because the checkout may contain another item's in-flight
changes.

### Review an item (reviewer role)

If the task brief says you are the independent reviewer, your only write
action is the verdict command at the end of the brief. Run your tests with the first of these
commands, and copy each from the brief, because another `herdr-scrum` on the machine may be an
older build:

```bash
herdr-scrum --board <board> item review test S-12 --token <token> -- cargo test
herdr-scrum --board <board> item review finish S-12 --verdict approved \
  --note "tests pass" --token <token> \
  --criteria-json '[{"index":1,"met":true,"note":"tested by hand"},{"index":2,"met":true}]'
herdr-scrum --board <board> item review finish S-12 --verdict rejected \
  --note "missing timeout regression test" --token <token> \
  --criteria-json '[{"index":1,"met":true},{"index":2,"met":false,"note":"nothing tests the timeout"}]'
```

Run every test and build command with `item review test`, in the foreground or in the
background. It has the output and the exit code of the command. The board then knows that you
wait for it, even if you end your turn until it is through. Without it, the board takes you
for stopped, ends the automatic review and leaves the item to the human. After the test has
ended you have a minute to go on. Do not run anything like this that does not end by itself,
such as a development server, and write shell syntax as `-- sh -c '...'`.

Judge every **acceptance criterion** on its own. The brief numbers them; name each by
that `index` (or by its `text`) in `--criteria-json`, and put your evidence, or what
is missing, in `note`. An approval is refused while a criterion is unmet or has no
verdict: reject instead. Leave the option out if the item has no criteria.

When the brief lists a **Definition of Done**, judge every entry and pass the results
with `--dod-json`. An approval must cover every entry, and you must not approve while
any entry is unmet. Run the check commands yourself, unless your brief says that they
have passed on the commit you review:

- Then do not run them again. Read the code, run the tests that belong to the acceptance
  criteria and try the change out instead. Run one again only if you suspect that its
  result depends on the environment.
- Leave the passed entries out of `--dod-json`; the board fills them in. Report only the
  entries without a check, which are still yours to judge.
- If a passed entry is unmet all the same, for example because no test covers the change,
  report it with `"met":false`. Your verdict counts.

Without such a result, report them all:

```bash
herdr-scrum --board <board> item review finish S-12 --verdict approved \
  --note "all green" --token <token> \
  --criteria-json '[{"index":1,"met":true},{"index":2,"met":true}]' \
  --dod-json '[{"text":"Tests pass","met":true,"note":"cargo test ok"},{"text":"CHANGELOG updated","met":true}]'
```

Each entry names the DoD item by `text` (case-insensitive) or 1-based `index`,
and carries `met` plus an optional `note`.

Rules for the reviewer role:

- **Read-only.** Do not modify code, commit, push, or move the item.
- Inspect the actual change with the commands in your brief. In `worktree` mode
  that is `git diff <base>...<branch>`, where `<base>` is the item's Base Branch.
  Then run the relevant tests or build commands, except those that your brief says have
  passed on this commit.
- Check every acceptance criterion.
- Reject only for what is worth another round of work: a criterion or Definition of Done
  entry that is not met in situations that really occur; a defect that causes wrong
  results, a crash, lost data or a security problem; existing behaviour that the change
  broke; missing evidence (say what is missing); in `worktree` mode, an implementation that
  depends on uncommitted changes. The same bar decides whether a criterion is met, and
  whether a limitation in the Completion Report matters.
- Approve in spite of anything smaller, such as a rare combination of circumstances,
  wording or style. If it is worth handling later, add it to the approval with
  `--follow-up "..."`, once for each. A human decides whether it becomes an item of its
  own, so make each one understandable by itself. Do not repeat the follow-ups that your
  brief lists. A rejection takes none, and no suggestions in its `--note` either.
- If your brief says that a conflict with the Base Branch is no reason to reject, do not
  reject for one, nor because the branch is behind, and do not try the merge: the Finalizer
  does that after the acceptance.
- If the brief lists why the item was returned before, check those reasons first. Reject if
  one that a human gave is not resolved. Then check whether the Rework broke anything else.
  Raise an older problem that the list does not name only if it reaches the bar.
- Record exactly one verdict. An approval keeps the item in Review for a human,
  unless your brief says that it is accepted without one: then nobody looks at the work
  after you, and it goes into the Base Branch. Approve only what you would merge
  yourself, and leave the checkout as you found it, because uncommitted changes stop the
  acceptance. A rejection also keeps it in
  Review for a human to act on, unless your brief says that Automatic Review returns
  the item: then the implementing agent gets your `--note` and everything you marked
  as unmet word for word, so name every problem, where it is, and what would resolve
  it.
- Do not return or accept the item yourself, whatever the command prints. `the next
  sync returns it for Rework` and `the next sync accepts it` mean that nothing is left
  for you to do.
- If you cannot complete the review, run the `item review cancel` command from your
  brief. Never just stop, except while an `item review test` runs: the board waits for your
  verdict.
- If `item review finish` fails because the item has no pending review, or your token
  does not match, a human went on without your verdict. Nothing is left for you to do.

Requesting a review is a human (or orchestrator) action:

```bash
herdr-scrum item review start S-12 --agent claude --dry-run   # preview brief
herdr-scrum item review start S-12 --agent claude --json      # spawn reviewer
herdr-scrum item review show S-12 --json                      # rounds and verdicts
```

`--agent` is optional: it defaults to `[review] agent`, then
`default_agent_kind`, then `claude`. If `[review] fallback_agent` is set, that agent reviews
instead while the default one is short of its quota; with `--agent` or `--agent-arg`, the chosen
agent does.

### Earlier work

If your brief says that an agent has already done a part of the item, do not start over. Look at
that first, with the `git log`, `git status` and `git diff` commands from the brief: the commits
are on your branch, and what was not committed is in your worktree. If the brief also names a
reference with other work, such as `refs/scrum/kept/s-12-0b0e5c1a`, take over what is still
needed from it, and mention in your summary what you left out.

### Rework

When a human or Automatic Review returns your item, you get a message with the reason,
or a new agent gets a brief with every reason so far. Continue from the existing work,
address each point, and report completion again with
`item move S-12 review --summary "..."`. If the message says that the merge into the
Base Branch failed, first merge that branch into the item's branch as it tells you, then
solve the problem in the merged code and test it. That is the one merge before your report,
so leave it out of the steps above. If you work on another machine than the
board's main one, the message may first tell you to run `git merge refs/scrum/incoming/s-12`:
commit what you have, then do that. All reasons stay in the history:

```bash
herdr-scrum item show S-12 --json \
  | jq '.events[] | select(.kind == "rework_requested" or .kind == "auto_rework_requested") | .note'
```

A returned item shows `↩` in In Progress and Blocked, and the latest return (who returned it,
when, which time, and the whole reason) above the description in the details until it is
Done. `item show --json` → `rework` is the latest return since the item was last accepted, or
`null`: `at`, `by`, `kind` (`review`, `checks`, `merge`, `human`, or `null` for an old
record), `reason` and `count`. Moving an item back to In Progress with `item move` is not a
Rework.

When the user asks you to return an item, use one command instead of a move plus a
prompt, and pass a longer reason on stdin:

```bash
herdr-scrum item rework S-12 "The retry has no test." --json
herdr-scrum item rework S-12 --from-file - --json < reasons.md
```

It starts a new agent if the old one is gone. If it says the agent is Waiting for
Approval, tell the user: only they can answer it. Do not start another agent.

An item that was done on another machine goes back there. The command does not wait for that
(`machine` in `--json` names it). If no agent goes on there, the item comes back to Review
with a `dispatch_failed` event that says why: report that, and do not return it again by
yourself.

### Finalize an item (finalizer role)

When the board configures `[finalize] agent`, a Review → Done move starts you
instead of moving the item. A board merges one item at a time: while you are at work,
other accepted items wait in the merge queue, and your `finish` or `fail` starts the next
one. Your brief names the item's worktree and branch, its Base Branch, and the exact
commands to call. Use that Base Branch even if the
configuration names another one by now: the work was cut from it.

Work only in the item's worktree: merge the Base Branch into the item's branch
(never push, never force) and run the relevant checks there. If your brief names a
commit that has passed every check and `HEAD` is still that commit after the merge, do
not test it again: run `finish` right away. Do not check out,
merge into or move the Base Branch, and leave the main checkout alone; `finish`
does that part. Then record the outcome. Copy the commands from your brief, because
another `herdr-scrum` on the machine may be an older build:

```bash
herdr-scrum --board <board> item finalize test S-12 --token <token> -- cargo test
herdr-scrum --board <board> item finalize finish S-12 \
  --note "tests pass together with main" --token <token>
herdr-scrum --board <board> item finalize fail S-12 \
  --note "no permission to write to the worktree" --token <token>
```

Run every test and build command with `item finalize test`, in the foreground or in the
background. It has the output and the exit code of the command. The board then knows that you
wait for it, even if you end your turn until it is through. Without it, the board takes you
for stopped, tells the human and starts to merge the next item. After the test has ended you
have a minute to go on. Do not run anything like this that does not end by itself, such as a
development server, and write shell syntax as `-- sh -c '...'`.

If your brief also has a command with `--needs-rework`, use that one when the item cannot
be merged without a change to its code: the tests fail on it together with the Base
Branch, or it is not obvious how to resolve a conflict. The board then returns the item
to its agent, which gets your `--note` as the reason. Say which tests fail or what
conflicts, what you think the cause is, and whether the merge is still on the branch.
Conclude or undo an unfinished merge first, and make the command your last step. Leave
the flag out for everything that no change to this item would solve, such as a problem
with the environment or tests that also fail on the Base Branch alone.

Never run `finish` unless the checks passed, now or earlier on this very commit: it merges the item's branch into the
Base Branch, removes the worktree, moves the item to Done, deletes the merged
branch, and closes the implementation workspace/tab/agent last. If you run in that
workspace, you are closed with it: make `finish` your last step and put everything
worth keeping in `--note`.

If `finish` asks you to retry, usually because the Base Branch has new commits,
nothing has changed: merge and test again as it says, then run `finish` again
with the same token. Any other error ends the round with the reason recorded, for
example uncommitted changes in the worktree or files in the main checkout that
would be overwritten. Do not work around it; the item stays in Review for the
human.

Your brief may say that you prepare the item **ahead**: the item before it is still being
merged. Then you work in a checkout made for that, on no branch, and merge the commit that the
brief names instead of the Base Branch. Leave the item's own branch and worktree alone: the
commits of the other item must not get there. `finish` and `fail` work the same. As long as the
other item is not merged, `finish` only records that yours is ready; it is merged by itself later,
and there is nothing left for you to do. A `fail` only counts once the other item is merged. If a
command says that the item is not prepared ahead any more, stop there.

Do not end your turn without `finish` or `fail`, except to ask the human a question or while
an `item finalize test` runs.
The board then tells them that you need them. After the answer go on as before: both
commands still work with the same token. If one of them says that there is no pending
finalize or that the token does not match, the human went on without you. Then there is
nothing left to do; do not merge anything.

Humans can inspect or bypass the gate. An item in the merge queue has the `state` `queued`
and the number of items before it in `ahead`; it needs nobody, and its turn comes by itself.
With `prepared_ahead` it is already being tested on top of the item before it, which `after` names:

```bash
herdr-scrum item finalize show S-12 --json
herdr-scrum item finalize cancel S-12     # also takes a queued item out of the queue
herdr-scrum item move S-12 done --force   # skip merge/cleanup
```

### Standup

```bash
herdr-scrum standup --json
herdr-scrum standup --since 48h            # Markdown
herdr-scrum standup --json --out standup.md
```

The report groups items that reached Review/Done in the window, items in
progress, and blockers. `--since` accepts `24h`, `7d`, `90m`, or an RFC3339
timestamp.

### Export

```bash
herdr-scrum export --format md
herdr-scrum export --format json --out board.json
```

Use `export` for a whole-board snapshot; use `item list --json` for a compact
machine-readable view.

## Quick reference

| Goal | Command |
|---|---|
| List boards and how each stands | `boards --json` |
| Active sprint + its items | `sprint current --json` |
| All items | `item list --json` |
| One item + history | `item show S-12 --json` |
| Create | `item new "title" --kind task --points 3 --difficulty medium --json` |
| Preview a sprint plan | `plan --from plan.json --dry-run --json` |
| Which machines there are | `hub status --json` |
| Start confirmed items, now or as soon as they can | `item start S-1 S-2 --queue --json` |
| Create sprint + items | `plan --from plan.json --doc doc.md --json` |
| Claim | `item move S-12 in-progress --json` |
| Say how far you are | `item steps S-12 2/5` |
| Block / unblock | `item block S-12 --reason "..."` / `item unblock S-12 --note "..."` |
| Finish | `item move S-12 review --summary "..." --json` (`--follow-up "..."` for what is left for later) |
| What agents left for later | `follow-up list --json` |
| How far is an item in Review? | `item show S-12 --json` → `stages` |
| Run the DoD checks, once before you finish | `item check S-12 --json` |
| Wait for another command in the background | `item test S-12 -- ./measure.sh` |
| Is a report from another machine waiting, and why? | `item show S-12 --json` → `arrived_report` |
| Request a review | `item review start S-12 --json` |
| Return for Rework | `item rework S-12 "reason" --json` |
| Was it returned, and why? | `item show S-12 --json` → `rework` (`at`, `by`, `kind`, `reason`, `count`) |
| Test for a review (reviewer) | `item review test S-12 --token ... -- cargo test` |
| Record a review verdict | `item review finish S-12 --verdict approved --token ...` |
| Inspect finalize | `item finalize show S-12 --json` |
| Test a merge (finalizer) | `item finalize test S-12 --token ... -- cargo test` |
| Record a finalize | `item finalize finish S-12 --token ...` |
| Standup | `standup --json` |
| Read the Increment | `sprint review --print --json` |
| Draft a Retrospective (writes nothing) | `retro write --draft --json` |
| Does the background timer work? | `watch status --json` |
| Diagnostics | `doctor` |
| Which commit is this build from? | `--version` |

## More detail

`references/cli.md` covers the full command set, JSON shapes, the sprint
lifecycle, configuration, and troubleshooting.

When the user asks about something that is not in there, such as a key of the board or a
setting, read the page for it in the
[documentation](https://github.com/maybewaityou/herdr-scrum/blob/main/README.md#documentation).
The two most likely ones are
[the board](https://github.com/maybewaityou/herdr-scrum/blob/main/docs/board.md) and
[configuration](https://github.com/maybewaityou/herdr-scrum/blob/main/docs/configuration.md).
Each page has a Chinese version for the user, such as `docs/board.zh-CN.md`.
