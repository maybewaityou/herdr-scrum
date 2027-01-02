# Working with agents

[← README](../README.md) · **English** | [简体中文](working-with-agents.zh-CN.md)

## Start an item

`item start` requires a **Ready** item on a repo-backed board. It opens a tab for the
item, starts the agent there and sends it the generated [task brief](#the-task-brief).
The [workspace mode](#workspace-modes) decides in which workspace and checkout that
happens. An item that is assigned to another machine, or `--on NAME`, [starts
there](machines.md#start-an-item-on-another-machine).

Use `--dry-run` to inspect the prompt and labels without changing anything. Moving an
item back to Ready (or Backlog/Cancelled) clears its link; in shared mode the managed
tab is also closed. A stale link whose agent no longer exists is cleared automatically
instead of blocking the next start.

The TUI runs real starts on a worker thread: the start dialog closes as soon as
you press Start, the board stays responsive while the worktree is prepared and
herdr boots the agent, and the header shows `starting S-1` until the link lands.
The card and the details show the current step and for how long it has been
running, such as `running setup… 42s`; the CLI prints each step to stderr.
Pressing Start again for an item that is already starting is ignored, and the
SQLite link step rejects a second start as a final guard. If you edit the item
during the setup, the agent gets the new text; if you move it out of Ready, no
agent starts.

### Earlier work

An item that is started again, for example after you have put it back to Ready or [taken it
back](machines.md#take-an-item-back) from another machine, does not begin from scratch if somebody
has already done a part of it:

- **commits** on its branch, such as `scrum/demo/s-12`, that the [Base Branch](#base-branch)
  lacks;
- **changes that are not committed** in its worktree. Those that have come back from another
  machine are kept at `refs/scrum/saved/s-12`. The start puts them into the worktree, still
  uncommitted. Which of them were staged is not kept.

The new agent goes on with them. Its brief says on which machine that was done, where to find it,
and to look at `git log` and `git diff` before anything else. If the item was [returned for
Rework](review-and-merge.md#rework), the reasons are in the brief as well. The command and the board
say what the agent goes on with:

```text
earlier:   S-12 goes on with the commits and the uncommitted changes on scrum/demo/s-12
```

- Such an item always starts in a [worktree](#worktree), also if the board has another workspace
  mode: only there does the agent find the branch. If the main checkout is already on the branch
  of the item, the agent works there instead: the kept changes go into the main checkout, and the
  brief says what is there.
- Nothing in the worktree is overwritten. If it has other changes than those that are kept, the
  agent goes on with what is in the worktree. The start and the brief name the reference with the
  others. The agent takes over what is still needed from there, and says in its [Completion
  Report](review-and-merge.md#completion-report) what it has left out.
- Kept changes only count as long as the branch is at the commit that they were made on.

On [another machine](machines.md#earlier-work-on-another-machine), the agent gets all of this as
well.

### Several items at once

To start several items at once, mark them with `Space` and press `s`, or pass
several keys to `item start`. The agents start in parallel and get the same agent
kind; use `worktree` mode so that they do not edit the same checkout. Every item
must be Ready, and for `item start` its dependencies must be finished: otherwise
nothing starts and the error names each item in the way. What has to wait can
[start later by itself](#items-that-start-by-themselves); on the board, `s` always
offers that. After that the starts are independent. A failed one stays in Ready while
the others run, the TUI lists it in the status line, and the CLI exits non-zero.

One worktree of a repository is created at a time, because Git can fail otherwise. So the
starts wait for each other for a moment, also those of different commands. The
[preparation](#prepare-a-worktree) runs in parallel.

### Items that start by themselves

You choose what is to be done, and the board starts each item once that is possible:

```bash
herdr-scrum item start S-1 S-2 S-3 --queue
```

What can start now does so at once. The rest waits in the start queue. On the board, mark
the items and press `s`: the dialog says which of them start now and what each of the others
waits for, and confirming it queues those. Nothing is ever started that you have not chosen
([ADR 0004](adr/0004-queued-items-start-by-themselves.md)).

- An item starts when everything it [depends on](commands.md#dependencies) is Done and
  [fewer items are at work](sprints.md#capacity-and-wip-limits) on this computer than
  `[wip_limits] in_progress` allows: In Progress, plus those whose agent the queue is
  starting. Items of other machines take up no room here, and wait for [room
  there](machines.md#queue-items-for-other-machines) instead.
  If you have several machines, you can also [let the queue
  choose](machines.md#let-the-queue-choose-the-machine) which one starts an item.
  Without that limit only the dependencies count. To start an item past the
  limit, run `item start` without `--queue`; it warns when that puts a machine over its limit.
- What it depends on also has to be merged, so that its worktree has that work. A
  [finalizer](review-and-merge.md#accept-and-merge) merges an item before it is Done. Without
  one an item is Done as soon as you accept it, and you merge its branch yourself. Until then the
  next one stays in the queue: `queued to start · waits for the merge of scrum/demo/s-1 (S-1) into
  main`. It starts with the next sync after the merge, a fast-forward included. What counts is the
  [base branch](#base-branch) of the item that waits, as it is in your repository, so pull after a
  merge on GitHub. An item without a branch of its own holds up nobody: it was not worked on in
  `worktree` mode, or you have deleted the branch.
- After a squash or a cherry-pick, Git cannot tell that a branch is merged. Then start the item
  that waits with `herdr-scrum item start S-2`, or delete the branch of S-1, which lets everything
  go on that waits for it. The details, `item show` and the command that queues an item say so as
  well. A plain `item start` never waits for a merge. It reminds you once if one is missing.
- The first in the queue starts first: in the order of the command, or on the board from top
  to bottom. One that still waits for a dependency lets later ones pass. One that was handed over
  and waits for the last work keeps its place meanwhile, as [Take a machine with
  you](machines.md#take-a-machine-with-you) says.
- The details and `item show` say `queued to start · waits for S-1`, `· waits for room, 2
  ahead` or `· next once In Progress has room`. The card has less room and says `starts after
  S-1`, `once S-1 is merged`, `start queue · 2 ahead` or `start queue · next`. In `item show --json` that is
  `queued_start`. The item stays Ready, and it is not [your turn](board.md#your-turn).
- Marked items that are in the queue already do not stand in the way of the others: the
  dialog lists them with what they wait for, and confirming it leaves them and their agents
  as they are. `item start --queue` refuses all the items instead, and names those.
- To take an item out of the queue, press `s` on it, then `c` and `y`, or run `item unqueue
  S-2`. That also works while its agent is being started. With marks, `s` is about the marked
  items, so clear them with `Esc` or `q` first. An item leaves the queue by itself when it leaves
  Ready or is archived. A plain `item start` starts it without waiting.
- If the start fails, for example because `setup` fails or the agent [asks
  something](#when-an-agent-asks-something-at-its-start), it is not tried again. The item
  stays Ready, leaves the queue and is your turn, and you are [told
  once](facilitator-and-notifications.md#notifications) why. The same happens when something
  it waits for is cancelled or archived. The others go on. It is no longer your turn once you
  start it, queue it again or move it.
- The agent is the one you chose when you queued the item. The brief and all other settings
  are those of the moment it starts, so you can still edit a queued item.
- No board has to be open, and closing Herdr or restarting the computer does not change the
  queue. The command that makes room starts the next item, in a Herdr tab next to the item's
  work, which closes by itself. What no command notices, such as an agent whose pane was
  closed, the next sync does, for example that of the [background
  timer](facilitator-and-notifications.md#background-timer). With several Herdr sessions, see
  [where an item starts](#several-herdr-sessions).
- `item start --queue --dry-run` shows the prompts of what would start now and what the
  others would wait for.

### Have an agent split the work

You need not write the items yourself. Tell an agent that has the [skill](#agent-skill) what
you want, in the repository and, with [several machines](machines.md), on the main machine of
the board. It splits that into items and shows you one table: what each item is, when it is
done, what it depends on, which machine does it, and when it starts. Nothing is on the board
until you confirm.

Then the agent creates the items and queues all of them, and you can close it. The board
starts each one by the rules [above](#items-that-start-by-themselves).

- Which machine does an item is your decision. The agent only proposes one, or leaves it to the
  queue if you have [said which machines come first](machines.md#let-the-queue-choose-the-machine).
- Accepting the items, unless the board has [Automatic
  Acceptance](review-and-merge.md#automatic-acceptance), adding further ones and
  [pushing](review-and-merge.md#push-what-is-merged) stay with you as well.
- The [skill](../skills/herdr-scrum/SKILL.md#split-requirements-and-queue-all-the-work) says
  how the agent goes about it, and has an example with two machines.

### Items from another machine

If this computer has joined the board of another one, that one can have agents work here. They
start by themselves as soon as the item arrives, without a limit and always in a worktree of
their own. [Have agents work on another machine](machines.md#have-agents-work-on-another-machine)
says what this computer needs for that, and which settings count.

If such an item is [returned for Rework](machines.md#return-an-item-for-rework), its agent here gets
the reason, or a new one starts in the same worktree. Once it is
[finished](machines.md#when-the-item-is-finished), its agent, worktree and branch here go away by
themselves.

## Workspace modes

```toml
workspace_mode = "shared"   # shared | per-item | worktree
```

### `shared`

This is the default. A start binds the board to one Herdr workspace named `<board name> ·
scrum`, opens a tab there for the item (labelled `[S-12] title`), and links the item to
the workspace/tab/pane/agent. In `herdr agent list` the agent is called
`scrum-<board-slug>-s-12`; its reviewer and finalizer start with `review-` and `finalize-`
(a slug that does not fit into Herdr's 32 characters is shortened). Later starts reuse the
same workspace and open another tab, so all of a project's agents live together. When the
workspace is created, its root tab is renamed and used for the first item instead of
leaving an empty tab behind. If the shared workspace was closed, the next start recreates
it; a concurrent first start is resolved atomically through SQLite (the loser closes its
duplicate workspace).

### `per-item`

Set `workspace_mode = "per-item"` to keep the old
behaviour: every start creates a dedicated workspace and no tab is tracked
separately.

### `worktree`

Set `workspace_mode = "worktree"` to give every item an isolated Git checkout.
The first start creates (or checks out) a branch named
`scrum/<board-slug>/<item-key>`, opens the worktree as [a Herdr workspace of its
own](#one-workspace-per-item), and runs the agent there; the
task brief's `{repo_root}` points at the worktree path. Restarting the same
item reuses its worktree by branch instead of creating another checkout, so the
new agent [goes on with what is there](#earlier-work), and a
failed start only closes the Herdr tab/workspace — the checkout and any
uncommitted work are left on disk. With `[finalize] agent` configured, the
Review → Done gate removes the worktree and the item's branch after the merge.
Otherwise this mode never removes either: finish with `herdr worktree remove
--workspace <id>` (or `git worktree remove <path>`) and `git branch -d <branch>`
once the work is merged.

Git still has a worktree on record when somebody has only deleted its directory.
Starting or restarting the item, a Rework with a new agent, starting a Reviewer (also when
Automatic Review starts one on a board without check commands), and the checks (including
accepting and Automatic Review) then create it again at its old path, on the item's branch,
and a warning says that uncommitted changes that were in it are gone. Only that
worktree's registration is cleared; other worktrees stay, and a locked one
(`git worktree lock`, for example because its disk is not mounted) is not cleared:
the command refuses and says why. If the worktree was removed, starting or restarting the item,
a Rework with a new agent and starting a Reviewer create it again at the path that the board
recorded for the item, also if Herdr has been told since to create worktrees in another directory.
If the directory is still there, but
another branch or a detached HEAD is checked out in it, nothing is changed. The
command refuses and gives the `git -C ... switch ...` command that switches the
directory back to the item's branch; run it yourself, because somebody may be
working there.

If `workspace_mode` is changed from `worktree` to `shared` or `per-item`, a Reviewer, the new
agent of a Rework and the Definition of Done checks (`item check`, accepting and Automatic Review)
stay with the item's work as long as its branch has commits that the Base Branch lacks: if the
worktree has been removed, they create it again first, at the place that the board recorded for the
item, also if Herdr has been told since to create worktrees in another directory. The board's
changes, progress and badges use that same branch as well, so they agree with the checks. Once
the branch has no commits or its commits are merged, they follow the new mode. Releasing an
item — on unlink, on archive, and for the items that a closing sprint or a timebox returns to
the backlog — uses the same mode: while the branch has unmerged commits, its managed tab stays
open, its workspace badges are cleared as in worktree mode, and its worktree, commit and
checkout stay where they are.

<a id="checkout-of-your-own"></a>No agent works in a checkout of your own. If you have the item's
branch checked out in another directory than [the worktree that the board has
created](review-and-merge.md#own-worktree), starting or restarting the item, a Rework with a new
agent, starting a Reviewer and the checks are refused, and nothing changes in there. The refusal has
the command that gets the branch back into the item's worktree: your directory keeps all its files
and stays at the same commit, on a detached HEAD. Run it, then try again. An item that the board has
not started is different, because you work on it by hand: the checks and the Reviewer look at it in
your directory, and only a start or a Rework with a new agent is refused.

Inside a worktree, `herdr-scrum` and the board shortcut use the board of the main
checkout. Only if there is none, or if the worktree already has a board of its own
from an earlier version, do they use one named after the worktree; archive that one
with `herdr-scrum boards archive <slug>` to get the repository's board. If the
board's `repo_root` is not inside a Git work tree (for example a workspace
directory holding several repositories), the start falls back to the default
`shared` mode and reports a warning instead of failing.

### One workspace per item

An item with a worktree has one Herdr workspace on a computer, from its start to its merge.
Everything that works on it there gets a tab in it: its agent, the agent of a Rework, the
checks, the Reviewer and the Finalizer. If you close the workspace, the next of them opens it
again. When a step has ended and nothing else is open in there, a tab named `shell` keeps the
workspace open for the next one.

It is grouped with the workspace of the repository, which also gets the tabs of an item that has
no worktree yet, for example while its commits arrive from [another
machine](machines.md#what-another-machine-has-finished). Which one that is:

- A workspace that you have open in the repository. If there are several, it is the one in which
  you run the command or have the board open, and otherwise the oldest.
- If there is none, the board opens one named `<board name> · scrum`. That is also so if you have
  the repository open only in a later tab of a workspace that began somewhere else, because Herdr
  goes by the first tab.

The next sync closes a workspace that the board has opened for the repository as soon as no
worktree is open any more. It stays if you use it: if you have renamed it, opened a tab or pane in
it, run a command there, or are looking at it.

The workspace of an item closes with everything in it when the Finalizer has merged the item. In
`worktree` mode it also closes when you cancel the item, but the worktree stays. If you have opened
a tab of your own in there or cancel the item from there, the workspace stays as well. What the
agent has left in the background [ends too](#programs-that-an-agent-leaves-running).

An older version may have opened the shared workspace of a board in the worktree of an item. It is
not used any more, in `shared` mode either, and also when the worktree is gone by now: the board
opens another one in the repository. You can close the old one when nothing in it is running. As
long as it is open and the worktree is there, this one item cannot have a workspace of its own, and
new tabs for it are in that of the repository.

### Commits

In `worktree` mode the reviewer diff and the finalize merge are based on
commits, so the built-in task brief asks the agent to commit its work on the
item's branch; moving a worktree item into Review prints a warning when its
checkout still has uncommitted changes (the move is not blocked), and the
review brief asks the reviewer to check `git status` / `git diff HEAD` as well.
In `shared` and `per-item` mode the reviewer inspects the working tree and
finalize has no branch to merge, so the brief does not require a commit. If you
do commit there, stage only the item's files, because the checkout may contain
another item's in-flight changes.

## Base Branch

A new item branch is cut from the item's **Base Branch**, whatever the main
checkout is on: `[boards.<slug>.worktree] base_branch`, else the global
`[worktree] base_branch`, else the branch of the main checkout. The start
records it on the item, and the reviewer's diff and the finalize merge use the
recorded branch, so changing the setting only affects items started later. A
restart keeps it for as long as the item's branch exists. `item edit KEY --base-branch BRANCH`
changes the recorded branch, and `item edit KEY --clear-base-branch` forgets it so the setting
applies again; the item's branch and the work on it stay. `item show` and the
TUI details show it. The start is refused if Git cannot resolve the branch, or
if none is configured and the main checkout is on a detached HEAD. Git may
resolve it as a local branch, a remote-tracking branch such as `origin/main`,
or a tag. The item's
own branch is never its Base Branch: if none is recorded or configured and the
main checkout is on the item's branch, starting and accepting the item are
refused until you switch the main checkout or set `base_branch`. In
`shared` and `per-item` mode there is no Base Branch, because nothing is merged.

When Git checks whether an item's branch is merged, it resolves the Base Branch by whatever
name it has: a local branch, a remote-tracking branch such as `origin/main`, or a tag. If Git
cannot resolve it, the branch counts as not merged, and nothing is deleted. The Start Queue
uses the same check for the work that an item depends on. A merge can only go into a local
branch: if the Base Branch is a remote-tracking branch or a tag and the item's work is not
merged there yet, accepting the item is refused with a message to set `base_branch` to a local
branch; the remote-tracking branch or tag is never changed.

Preparing the next item of the Merge Queue ahead and bringing saved progress back after
`item take-back` resolve the Base Branch as Git does as well. A dispatch to another Machine
needs a real local branch, because that Machine follows the Base Branch as a branch of its own:
a name such as `main~1` or `main^{commit}` is not one, even though Git resolves it, and if the
Base Branch is a remote-tracking branch or a tag, the item is refused before anything is sent,
with a message to set `[worktree] base_branch` to the local branch to follow. `hub status` on the
Main Machine gives the same advice when the configured Base Branch is not a local branch, or
does not exist. If the item was started from a remote-tracking branch or a tag and its branch
still exists, it keeps that recorded Base Branch, so changing the setting alone does not help:
the refusal says so, and gives the command that records the local branch on the item and keeps
its work, `herdr-scrum --board <slug> item edit <key> --base-branch <branch>`. An item in
the Start Queue is given up the same way: it leaves the queue once, the human hears why, and
nobody tries again.

Other computers that show the board of this one [get the new commits of this
branch](machines.md#the-base-branch-on-every-machine) by themselves.

## Prepare a worktree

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
2. The `[worktree] setup` command (for example `pnpm install`) runs with `sh` in the
   worktree, and finds the programs that
   [your shell finds](#which-path-setup-and-checks-use).

If either step fails, or takes longer than `setup_timeout_secs` (default 600), no
agent is started and the item stays in Ready. The error ends with the last output
of the command, and the item's history keeps it as a `preparation_failed` event.
Every start runs both steps again, so once the cause is gone, just start the item
again; the command should therefore cope with a worktree that is already set up.
A setup that is cut short, by the timeout, Ctrl-C or quitting the TUI, is stopped
together with everything it started. The reviewer and the finalizer use the
worktree as they find it.

```toml
[worktree]
# base_branch = "main"  # new worktrees start here and merge back; default: the main checkout's current branch
# setup = "pnpm install"     # runs in the worktree before every agent start
# setup_timeout_secs = 600   # also limits copying the files in .worktreeinclude
```

### Which `PATH` setup and checks use

In a terminal, and in the tabs of Automatic Review, the setup and the
[Definition of Done](review-and-merge.md#definition-of-done) checks use the `PATH` you
have there, including what `nvm use` or a virtual environment has changed. A board that
you open in Herdr is started by the Herdr server, whose `PATH` often lacks nvm, bun or
Homebrew. So there, and in the plugin's hooks, they use the `PATH` of your shell:

- herdr-scrum starts `$SHELL` once as a login and interactive shell, when the first
  setup or check needs it, and takes over its `PATH` and nothing else. zsh, bash and
  fish work. After a change to your startup files, quit the board with `q` or `Ctrl-C` and
  open it again.
- That shell has no terminal, so what your startup files print is not shown, and a
  question in them gets no answer. It is stopped with all it started once its `PATH` is
  known, or after 10 seconds.
- If there is no answer, or `$SHELL` is not set, they use the `PATH` of the Herdr
  server. When a command then fails, its output ends with a line that says so.

## Agent kinds and arguments

`default_agent_kind` is the agent that `item start` and the start form on the board use
unless you choose another. Without it, that is `claude`.
In the TUI the Agent field is a dropdown of herdr's supported kinds: Enter/Space opens
it, ↑/↓ or j/k selects, Enter confirms. A `default_agent_kind` that is not in the
built-in list is still offered first so custom values stay selectable.

Herdr supports kind-specific native agent arguments. Configure them per kind in the
[configuration](configuration.md) to apply them to every start, including the TUI `s`
flow:

```toml
default_agent_kind = "claude"

[agent_args]
claude = ["--dangerously-skip-permissions"]
```

`--agent-arg` on the CLI replaces all configured arguments for that start, also those of the
table below. Note that a shell function such as
`cc () { claude "$@" --dangerously-skip-permissions; }` is not an executable, so herdr cannot launch it by name; the `agent_args`
equivalent is what makes `cc`-style launches work.

<a id="extra-agent-args"></a>More arguments can depend on what the agent is for, such as a lower
reasoning effort for easy items. `[extra_agent_args.<kind>]` has those of one kind, and they come
after the ones of `[agent_args]`:

```toml
[agent_args]
claude = ["--dangerously-skip-permissions"]

[extra_agent_args.claude]
easy = ["--effort", "medium"]
medium = ["--effort", "high"]
hard = ["--effort", "xhigh"]
review = ["--effort", "high"]
finalize = ["--effort", "medium"]
```

| Name | The agent that gets them |
|---|---|
| `easy`, `medium`, `hard` | the one that works on an item of this [difficulty](commands.md#difficulty), also a new one after a [Rework](review-and-merge.md#rework). An item without a difficulty counts as medium. |
| `review` | a [Reviewer](review-and-merge.md#agent-review), however hard the item is. The [fallback](review-and-merge.md#fallback) gets those of its own kind. |
| `finalize` | a [Finalizer](review-and-merge.md#accept-and-merge), however hard the item is |

- Every name can be left out. Then nothing is added, and no effort is set for you. A wrong name
  is an error that lists the right ones.
- Unlike `[agent_args]`, `[extra_agent_args]` does not take a list per kind directly: writing
  `claude = [...]` under `[extra_agent_args]` is an error that says to write
  `[extra_agent_args.claude]` with `easy`, `medium`, `hard`, `review` or `finalize`.
- The arguments are those of the agent itself, so each kind has its own: `--effort` for `claude`,
  `--thinking` for `pi` and `omp`, `-c model_reasoning_effort=...` for `codex`. Another model for
  hard items works the same way.
- Do not write the same argument in both tables. The agent would get it twice, and what it makes
  of that is up to the agent.
- The environment variable `CLAUDE_CODE_EFFORT_LEVEL` takes precedence over `--effort`. If it is
  set, also in the settings of Claude Code, the effort here has no effect.
- An item gets the arguments for the difficulty that it has when its agent starts, so you can
  still change it while the item is in the [queue](#items-that-start-by-themselves). An agent that
  is running keeps what it was started with, also when its item is returned.
- `item start S-1 --dry-run` prints the arguments. `item review start` and `item finalize start`
  do so with `--dry-run --json`, as `agent_args`.

## The task brief

The task brief is built from a template. Set inline text or a file (not both)
in `[start]`; unknown placeholders are kept as-is and `doctor` lists them:

```toml
[start]
# prompt_template = "Working on {key}: {title}\n\n{description}"
# prompt_template_file = "/absolute/path/to/brief.md"
```

Placeholders: `{key}`, `{title}`, `{kind}`, `{priority}`, `{points}`, `{repo_root}`,
`{description}`, `{acceptance}`, `{earlier_work}` (what somebody has done on the item
before, empty if nobody has, see [Earlier work](#earlier-work)), `{rework_reasons}` (why the item was returned from Review
so far, empty if it never was, see [Rework](review-and-merge.md#rework)),
`{definition_of_done}` (see [Definition of Done](review-and-merge.md#definition-of-done)),
`{commit_instructions}` (the steps before the report in `worktree` mode, empty in `shared`
and `per-item`), `{steps_instructions}` (how to report the steps of the work, see
[How far an agent is](#how-far-an-agent-is)), and `{report_instructions}` (the commands to
report completion or a blocker, see [Completion Report](review-and-merge.md#completion-report),
and to [wait for a command](#item-test)).
A custom `worktree` brief that omits `{commit_instructions}` still gets these steps appended, so
the finalize merge cannot silently miss uncommitted work; `{earlier_work}`, `{rework_reasons}`,
`{steps_instructions}` and `{report_instructions}` are appended to every brief that omits them.
Unset fields render as `(none)`. The built-in template is used when neither field is set.

The steps before the report are to commit the work and, if the Definition of Done has an
entry with a `check`, to get by with one full run of the checks per item: the agent runs
only the tests of its changes while it works, commits, merges the [Base Branch](#base-branch)
once if a [Finalizer](review-and-merge.md#accept-and-merge) is set, runs [`item
check`](review-and-merge.md#item-check) once, and reports as soon as that has passed. Without such
an entry, and in `shared` and `per-item` mode, the built-in template only asks for the relevant
tests. A Rework message says the same.

<a id="merge-once"></a>The Base Branch often has new commits again by the time the checks have
passed. The agent does not merge and check a second time because of them: that would repeat all
checks, and the Finalizer merges the newest Base Branch and tests the result anyway. The price is
that a conflict with these commits only shows when the item is merged. The Finalizer resolves it
if it is obvious how; if not, the item [goes back to its agent](review-and-merge.md#unmerged).

- After a failed check, the agent fixes it, commits and checks again, without another merge. It
  merges once more in two cases only: the cause is already fixed on the Base Branch, or the item
  says that it waits for what another item brings.
- After a [failed merge](review-and-merge.md#unmerged), the agent merges the Base Branch first and
  then solves the problem. This takes the place of the merge before the checks.

Agent briefs call `herdr-scrum` by name if that leads to the running build, and by its
full path otherwise.

Branch names and references in commands of briefs are quoted where the shell needs it:
an ordinary name stays as it is, and one with a quote, `$` or `;` still reaches Git as
one word.

### Language

```toml
agent_language = "en"       # briefs and agent replies: en | zh | any language name
```

`agent_language` controls the language of every agent-facing brief (`item
start`, `item review start`, and the finalize gate) and asks the agent to
narrate, write `--note` text, and summarize in that language. `en` (default)
and `zh` use built-in localized briefs; any other non-empty value (for example
`"Japanese"`) keeps the English brief and appends an explicit instruction to
answer in that language. Commands, code, identifiers, and command output are
left untouched. This setting is independent of `[ui] locale`, which only
localizes the TUI. A custom `[start] prompt_template` remains authoritative but
still gets the language instruction appended.

## When an agent asks something at its start

An agent can have a question of its own before it takes any work. Codex, for example,
asks whether you trust the folder the first time it runs in a repository. Only you
answer that: the brief is not sent, and the board stops with a message such as:

> S-1 needs you: the Reviewer codex is Waiting for Approval in ~/work/demo; answer it
> (`f` on the board), then start the review again (`v`)

On the board, such a message names the keys that `[keys]` binds for `focus` and the action,
and names the action as `no key` when it has none; the details, the history and the status
line do the same. The command line has no keys, so there it names the commands, such as
`item focus S-1` and `item review start S-1`.

1. Press `f` on the item (or the key bound to `focus`), or run `herdr-scrum item focus S-1`,
   to get to the agent, whose tab is still open. Answer it there.
2. Start it again with the key in the message (or the command). That closes the old tab and
   starts a new agent, which gets the brief:

| Who asked | The item stays in | Start it again |
|---|---|---|
| The Reviewer, also that of [Automatic Review](review-and-merge.md#automatic-review) | Review | `v`, or `item review start S-1` |
| The Developer Agent of an item you started or queued | Ready | `s`, or `item start S-1` |
| A new Developer Agent for a [Rework](review-and-merge.md#rework) | Review | `w`, or `item rework S-1 "reason"` |
| The Finalizer | Review | `d`, or `item move S-1 done` |

Codex remembers its answer for the whole repository, including the worktrees of all its
items, so this happens once per repository. The item's history keeps the message. You are
only [notified](facilitator-and-notifications.md#notifications) when nobody had asked for
the agent just then, as with Automatic Review or a queued item; otherwise the command or the board shows
it.

To notice such a question, every start watches a new agent for five more seconds before
it sends the brief. When an agent does not start for another reason, the message says
which, and its tab is closed.

## Send a message to an agent

`item prompt` sends a message to the agent already linked to an item
and records a `prompted` event. `--from-file -` reads stdin. It fails when the
item has no linked agent or its agent is in
[another Herdr session](#several-herdr-sessions), and it does
**not** retry `agent_blocked` or `agent_prompt_stalled`; inspect the pane before
resending. The TUI `p` key
opens a form for the message and sends it in the background. If it does not arrive,
the board says why, and `p` brings the text back until a message for that item has
arrived or you quit the board.

It sends only to an agent that can be confirmed as the one linked to the item: it is in the
item's pane, which Herdr still gives to the item, or it has the agent session that was
recorded with the link. A name alone does not count, because people give names and another
agent can have the same one later. An agent that was renamed, moved to another tab, or whose
session Herdr has restored is still the same. If nothing confirms the linked agent, nothing
is sent and the command or the board says why.

If the agent works on [another machine](machines.md#write-to-an-agent-there), the message
goes there, and the command says where that is. It does not wait for the agent to get it.

`item prompt --capture` (optionally `--capture 80`) also records the agent's
recent output after delivery (default 40 lines) as an `agent_output` event,
capped at 2 KB. `sync --capture` does the same for every item whose status
changed. Capture failures are warnings; the prompt or sync still succeeds.
Both event kinds appear in the TUI details overlay and `item show --json`.

## Go to the agent of an item

`item focus`, or `f` in the TUI, jumps to where an item is being worked on: to
the Finalizer while a merge is under way, to the Reviewer during a review, and
otherwise to the Developer Agent. An agent that
[has a question at its start](#when-an-agent-asks-something-at-its-start) comes
before all of them, and then one that [waits for you in
Review](#when-an-agent-waits-for-you-in-review). If the agent is not running, it goes to the tab the agent was
in, then to its workspace. If the workspace is closed as well but the item's
worktree still exists, the worktree is opened again. When there is nowhere to go,
the message says why: the item has not been started, for example, its worktree
was removed after the merge, or it is worked on in
[another Herdr session](#several-herdr-sessions).

If the agent is on another machine, that one is asked to show it, and you select the machine in
Herdr: see [Go to an agent on another machine](machines.md#go-to-an-agent-on-another-machine).

## How an item follows its agent

`sync` maps agent states onto linked items: `working → In Progress`, `blocked → Blocked
(by agent)`, and `done`/`idle → Review` (idle only counts after a short grace period, so
the initial idle state right after `start` is not mistaken for the end of a run). Linked
work whose agent or pane disappeared is also returned to Review. Either way the item is
marked as having no [Completion Report](review-and-merge.md#completion-report). A
human-set block is never cleared automatically.

An agent's status reaches the board as soon as it changes, whether or not the
board is open: Herdr then runs the plugin's event hook. Agents that do not work
on any board cause no write. If an agent goes idle within the grace period, the
hook waits until it is over. It does the same for a Reviewer or a Finalizer that
stops soon after it has started, and looks again as soon as the grace is over.
While an agent waits for its checks or for a test of its own, the hook does not
wait with it, so it holds none of Herdr's plugin command slots. The process that
ends the checks or the test has the board sync when the agent counts as stopped,
so the board follows also without an event, a background timer or a live
connection. Herdr reports no change when the pane of a working
agent is closed; the next sync or TUI refresh notices that.

An agent that starts [`item check`](review-and-merge.md#item-check) in the background and ends
its turn until the checks are through has not stopped. The item stays In Progress, and the card,
the details and `standup` say `checking` instead of what Herdr reports, or `queued` while the
checks wait in the [Check Queue](review-and-merge.md#check-queue). Once the checks have
ended, the agent has a minute to go on; if it is still at rest then, the item goes to Review as
above. It does not matter whether the agent or you have started the checks. If their process was
killed, or the computer restarted, that counts as their end. An agent that exits while they run
still goes to Review at once, and one that is Waiting for Approval is still Blocked.

<a id="item-test"></a>The same goes for any other command that an agent waits for in the
background, such as a long measurement, if it runs the command like this, as its brief says:

```bash
herdr-scrum --board demo item test S-1 -- ./measure.sh
```

- The board says `working` until the command has ended. The minute after that, a killed process,
  an exit and an approval count as for the checks.
- The output and the exit code are those of the command. It runs in any case: if the board cannot
  take it down, for example because the item is already in Review, an agent that ends its turn
  counts as stopped, as it does without `item test`.
- A command counts for `[agent_tests] max_mins` (default 60 minutes; 1 to 1440). After that it does
  not keep the item In Progress any more, but goes on itself. The same setting counts for the tests
  of a Reviewer and a Finalizer. On the machine that runs the command, its own setting counts; a
  command that already runs follows the setting as it is read now, without a restart. What else
  runs in the pane, such as a server that the agent has left running, never counts: the board
  cannot tell it from something that the agent waits for.

An item that you hand back to its agent, with `item move KEY in-progress`,
`item unblock` or `item rework`, stays In Progress until the agent has worked on
it and stopped, even if it had stopped before. If the agent is Waiting for
Approval at that moment, the item becomes Blocked and the command says so.

The agent of an item can also be on [another
machine](machines.md#while-an-agent-works-on-another-machine). That machine then says how it is,
and `sync` on the main machine leaves the item alone.

### When an agent waits for you in Review

An item in Review can have a Developer Agent that is still at work, a Reviewer and a
finalizer. As soon as one of them is Waiting for Approval, the item is in Blocked, like one
in progress. The card says which of them it is and which key leads there, such as `⚠ Reviewer
waits for you: f`. If several wait, it names the one that has waited for the longest.

Once you have answered, the item is back in Review and goes on from there: its checks, the
review, your acceptance and its place in the [merge
queue](review-and-merge.md#one-merge-at-a-time) are as they were. It is the same if the agent
stops or exits, and if it hands in its result while the item is in Blocked. What Review
allows works all the time, such as cancelling the review or the merge.

`u` and `item unblock` do nothing here except to say where the agent is, because only an
answer helps it. If you or an agent block the item with a reason, that is something else: it
leaves Review and stays Blocked until somebody takes that back.

`item list --status blocked`, `item show` and `standup` have such an item among the blocked
ones, and `item list --status review` lacks it. With `--json`, `waiting` names the agent.
Everything that shows an item by status goes by the column, as on the board, such as `sprint
review`, `retro write`, `export` and the messages of commands. A backup keeps the status
itself, without the wait.

## How far an agent is

The task brief asks the agent to divide its work into 3 to 8 steps at the start, and to report
after each one how many are done:

```bash
herdr-scrum item steps S-1 0/5      # divided into five steps, none is done yet
herdr-scrum item steps S-1 2/5
```

The details and `item show` then say `steps: 2/5`, and the card has [a bar](board.md#cards). This is what the agent itself says: it is
neither points nor acceptance criteria, and the board checks nothing. The total can be 1 to 99
and may change on the way, and fewer steps may be done than before.

Steps can only be reported while the item is In Progress, and they are not part of its history.
If the item is Blocked only because its agent had to get your approval for this very command, the
report goes through and the item is In Progress again.
Each round of work begins without any, so starting an item, returning it for
[Rework](review-and-merge.md#rework), reopening it and moving it back to Ready clear them. A
block does not. The Rework message asks the agent to report anew.

The agent of an item that this computer works on [for another
machine](#items-from-another-machine) reports in the same way, and the board of that machine
[shows it as well](machines.md#while-an-agent-works-on-another-machine).

## Programs that an agent leaves running

An agent may start a server or a long command in the background and forget about it. When the
board ends the agent, it ends these programs as well:

- when you [take the item back](machines.md#take-an-item-back), on the computer where the agent
  is
- when you cancel the item
- when the item is Done and its tabs are cleaned up
- for a Reviewer or a Finalizer, when the board closes its tab. What the agent of the item has
  started goes on.

While an item is in Review, everything that its agent has started goes on: it may have left a
server running for you to try. Nothing ends either if the board leaves the pane of the agent open,
for example because you cancel the item from its workspace or have a tab of your own in there.

The programs are asked to end (`SIGTERM`), and what still runs after five seconds is killed. That
happens in the background, so neither the board nor a command waits for it, and nothing fails
because of it. The history of the item then says what has ended, such as `ended what an agent had
left running: node (1), yes (32)`.

**Your own programs go on**, also those in the worktree of the item. So a program only ends if it
is certain that the agent has started it: it comes from the agent's pane, or has the id of that
pane in its environment, or was started by such a program or together with one. Where it works is
never enough. Other agents, their checks and what the board itself runs are not touched.

These go on as well, and you are told which they are, with their process ids:

- what has begun in the worktree of the item since its first agent, has no terminal and may be
  yours. On macOS that includes programs of the system, such as `sleep` or `yes`, if nothing else
  that the agent has started belongs to them: the system does not say where they come from.
- what others may use by now, such as `tmux`, `ssh-agent` or Docker
- what was in the pane before you linked the item to it by hand
- what even the system cannot end

They are in the history of the item. If the board is open, its status line says it once, and with
[notifications](facilitator-and-notifications.md#notifications) on, you get one. To end such a
program, run `kill` with its process id.

## Several Herdr sessions

A sync only judges the agents of the Herdr session it runs in. Items whose agent
was started in another session stay as they are until something syncs there, and so
does their Automatic Review. The same goes for a Reviewer or Finalizer, which can run in
another session than the item's agent: it belongs to the session that you started it
from. The board shows the state of all of them. What the item's agent is doing right now,
such as `working` on the card, is only known in its own session: in the others, the card,
the details and the standup show no status for it. Only when a session [has
ended](#when-a-session-has-ended) do the others look after its items.

An item in the [merge queue](review-and-merge.md#one-merge-at-a-time) is merged in the
session that it belongs to, by the next sync there. If that takes longer than two minutes,
the items behind it go first; it keeps its place and follows once something syncs in its
session. An item in the [start queue](#items-that-start-by-themselves) starts in the session
in which you queued it, by the same rule. If the session has ended, neither has to wait for
it: when it is the item's turn, the session that notices first merges or starts it. An item for
[another machine](machines.md#queue-items-for-other-machines) belongs to no session here.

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

### When a session has ended

Its agents, tabs and workspaces are gone then, and the next sync in any other session looks
after its items:

- What only has to be started goes on at once, in the session that notices first: the checks
  and the next step of an Automatic Review, or an item whose turn in a queue has come.
- Its agents count as gone after nobody could reach the session for about two minutes. An
  update of Herdr also interrupts a session, but only for a moment; if it is back before
  that, nothing changes. Otherwise the same happens as when an agent exits in this session:
  an item that is In Progress, or Blocked by its agent, comes to Review without a Completion
  Report and makes room in In Progress, and a review or merge that was going on is aborted.

What you have blocked yourself stays blocked. The item still belongs to the session that has
ended until `item start` or `item rework` brings it a new agent, but nothing sends you there
any more. There is no line about a tab that stays open, and no `tab_left_open` event.
`item prompt` says that the session has ended and which commands bring the item a new agent
in this one. `item focus` opens the item's worktree; without one, it says why there is
nowhere to go. If nobody can tell whether the session has ended, as in a sandbox that hides
the sockets of Herdr, it counts as one that still exists.

### When Herdr starts again

Herdr restores your workspaces with their ids, names and agents, and the items in them go on as
before. But it gives the id of a workspace that you have closed to the next new one. So after
Herdr has started again, or an update has handed its panes over to a new server, the board first
makes sure for each workspace on record that it is still the same. One of these has to be so:

- An agent in it has the name or the agent session that the board knows.
- It is called as at the last sync, or as the board names it. A name that Herdr gives by itself,
  such as that of the directory, does not count.
- A shell in it is older than the record, as after an update of Herdr.

A workspace that none of them shows to be the same counts as closed, with its tabs and agents,
even if that is a mistake: a new agent is better than a message to the wrong one. An item whose
agent was in there then goes on as if the agent had exited. `item rework` and `item start` bring
it a new one, `item focus` opens its worktree, if it has one, and nothing goes to whoever has the
id now. The ids on record stay, with `gone:` in front, such as `pane=gone:w5:p1` in the details of
the item. To keep the agent after such a mistake, link it again with `item link`.

If you have given a workspace or an agent another name, the board knows that from the next sync
on. When you update from a version that did not look for this yet, it does the same once.

Which agent is the one linked to an item is decided apart from this. When an item is linked or
started, the board records the agent session that Herdr reports, and the next sync fills it in
if it was not known yet. An agent counts as the same only if it is in the item's pane or has
that session; a name alone never shows it. Another agent that takes the name or pane of the old
one gets nothing: `item prompt` says why, and `item rework` starts a new agent and says why.

Stopping the agent of an item follows the same rules: when the item is finished, cancelled or
taken back, or a new start replaces an earlier agent, the pane that is closed is the one of the
agent confirmed this way. A renamed agent is still closed where it is now; another agent that
has taken its name or pane stays. When nothing confirms it, no pane is closed. Without an agent
session on record, it goes by the item's pane, or by the agent's name when the item has no pane,
as before.

## Badges in the Herdr sidebar

`sync` and `badges` publish `scrum_key`, `scrum_status`, `scrum_agent`,
`scrum_points` and `scrum_sprint` tokens on each linked tab's pane. In shared
mode the workspace itself carries a summary instead: `scrum_items`,
`scrum_working`, `scrum_blocked` and `scrum_review`. In per-item and worktree
modes the item tokens stay on its dedicated workspace. Herdr rejects dotted token keys,
so the names use underscores. Add the custom tokens to your sidebar config,
for example `rows = [["state_icon", "workspace", "tab"], ["agent", "$scrum_status"]]`.
The `startup` hook reapplies badges to every board after a server restart.

## Agent skill

`skills/herdr-scrum/` is a portable [Agent Skill][agent-skills] that teaches a
coding agent how to work the board through the CLI: read the active sprint,
file and claim items, [split what you want into items](#have-an-agent-split-the-work),
report blockers, move finished work to Review, and build a standup. It follows the
same rules as the board — above all, **Done is a human decision** unless the board
opts into `review.auto_done`; an independent reviewer records a verdict and never
moves the item to Done itself. What a Reviewer or a Finalizer has to do is in the brief that it
gets, and the skill only points there.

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
`herdr-scrum` binary through `HERDR_SCRUM_BIN`, an optional `.herdr-scrum-bin`
file, `PATH`, the checkout's `target/release/`, or an installed Herdr plugin
(`~/.config/herdr/plugins/github-installations/<plugin>/<install>/checkout/target/release/herdr-scrum`),
so agents do not need the binary on `PATH`. It never runs
`./target/release/herdr-scrum` from the current directory.

[agent-skills]: https://agentskills.io
[skills-cli]: https://skills.sh
