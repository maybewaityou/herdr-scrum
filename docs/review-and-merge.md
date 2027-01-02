# Review and merge

[← README](../README.md) · **English** | [简体中文](review-and-merge.zh-CN.md)

How an item gets from its agent's report to Done. The agent hands it in with a
[Completion Report](#completion-report); you [look at the changes](#looking-at-the-changes)
and may ask [another agent for a review](#agent-review). Then you [accept](#accept-and-merge)
the item, which can also merge it, or return it for [Rework](#rework).
[Automatic Review](#automatic-review) and [Automatic Acceptance](#automatic-acceptance) take
these steps without you. What is merged stays on this computer until you
[push](#push-what-is-merged) it.

## Completion Report

An agent that stops is not necessarily finished: it may be asking a question. The
task brief therefore asks it to say so. Its last step is

```bash
herdr-scrum --board my-repo item move S-12 review --summary "Added a retry; tests pass"
```

which moves the item to Review and stores the summary (`--summary-file FILE`, or
`-` for stdin, for longer ones). `item show`, the TUI details and the review brief
show this Completion Report. The review brief has a `>` in front of each of its lines and says
where it ends, so nothing in it passes for a part of the brief. An agent that is stuck runs `item
block S-12 --reason "..."` before it asks, and `item unblock S-12` once it has its answer.
The commands in the brief name the board and run the build that wrote it.

An agent that stops without a report still lands in Review, so that nothing waits
unseen, but the item is marked: `⚠ no report` on the card, and a note in the
details, the Done dialog, `item show`, the review brief and the notification. If
it only had a question, answer it; the agent can report from Review as well,
which removes the mark. When an item goes back to In Progress, its report stays
in the history only.

An agent on another machine reports in the same way, and the item is then reviewed and merged
on the main machine; see [What another machine has
finished](machines.md#what-another-machine-has-finished).

## Looking at the changes

`D` in the TUI shows what an item has changed, so that you can judge it before you
accept it. How large that is, such as `+131 -36`, is [on its card](board.md#cards) as long as it is
in Review. The board has no diff viewer of its own: it runs your command in a Herdr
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
- The commits of an item that an agent does on [another
  machine](machines.md#look-at-the-work-there) come here with its Completion Report. Until
  then `D` says on which machine they are.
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
`PATH` of the Herdr server; [Install](../README.md#install) shows how to link `herdr-scrum`.

## Definition of Done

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
# max_running = 1    # how many items this computer checks at a time, see Check Queue

# A board can replace the global DoD:
[boards.my-repo.dod]
items = [{ text = "Docs build", check = "mdbook build" }]
enforce = "block"
```

- The built-in task briefs (en/zh) include the checklist through the
  `{definition_of_done}` placeholder; a custom `[start]` template that omits
  it still gets the checklist appended. In `worktree` mode the checklist leaves out the
  check commands and marks the entries that [`item check`](#item-check) checks, because that is
  what the agent runs. In `shared` and `per-item` mode the agent runs the commands itself, so
  the checklist has them.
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
- <a id="gone-worktree"></a>In `worktree` mode, nothing is checked in the main checkout while
  it lacks the work: if the item's branch exists, but has no worktree, `item check` and
  accepting are refused and give you the command that opens the worktree again. The command
  creates it again at the path that the board recorded, even if Herdr has been told since to
  create worktrees in another directory. If only the directory was deleted and Git still has
  the worktree on record, it is created again at its old path first, with a warning that
  uncommitted changes that were in it are gone. Only
  that one registration is cleared; a [locked](working-with-agents.md#worktree) worktree is
  not, and the refusal says why. If the directory exists, but another branch or a detached
  HEAD is checked out in it, nothing is changed: the refusal gives the `git -C ... switch
  ...` command that switches it back to the item's branch. With `enforce = "warn"` the item
  is accepted with a warning. What has passed on the commit of the branch still counts, and
  once the Base Branch has all commits of the branch, for example because a merge was
  interrupted afterwards, accepting skips the checks with a warning instead of asking for the
  worktree.
  Opening a worktree again does not [prepare](working-with-agents.md#prepare-a-worktree) it,
  so run your `setup` there if the checks need it. The checks do run in the main checkout if
  that is on the item's branch, or if the item has no branch. If `workspace_mode` was changed
  from `worktree` to `shared` or `per-item`, they stay with the branch while it has commits
  that the Base Branch lacks, creating the worktree again at its recorded path if it is gone;
  once the branch has no commits or its commits are merged, they follow the new mode. If you
  have the branch in a
  directory of your own, they run there only if the board has not started the item; otherwise
  they are [refused](working-with-agents.md#checkout-of-your-own).
- Checks find the programs that your shell finds, also from a board in Herdr; see
  [which `PATH` they use](working-with-agents.md#which-path-setup-and-checks-use).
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

### Check Queue

The checks of several items can run at the same time. If that is too much for your computer,
set how many may:

```toml
[dod]
max_running = 1
```

Whoever comes when that many are going on waits for their turn, first come, first served:

- The queue is for the whole computer. The checks of all boards are in it, whether an agent or you
  run `item check`, Automatic Review runs them, or an item is accepted that still has something to
  check. Each computer goes by its own setting, also for the items that [another
  machine](machines.md#start-an-item-on-another-machine) has given to it. `doctor` shows the limit.
- While an item waits, its card says `check queue · 2 ahead`, and the details and `item show` say
  `queued to be checked · 2 ahead`. The number includes the checks that are running. This also
  holds while an item waits to be accepted and still has checks to run: `item show` says the same
  under `dod checks`, and `item show --json` has the number in `acceptance_ahead`, `null` when it
  does not wait, while `check_round.ahead` is only about a Check Round. The item stays in its
  column, and an agent that waits for its checks [has not
  stopped](working-with-agents.md#how-an-item-follows-its-agent). A copy of the board on another
  machine shows the same number, written down by its main machine, so it can be a little late.
- With `max_running` greater than 1, a run that waits for a checkout directory that another run
  uses does not take a place while it waits, so runs in other directories can go on before it.
  Items that share a checkout (`shared` and `per-item` mode) still take turns on it, and the
  order is otherwise first come, first served. In `worktree` mode each item has a checkout of
  its own, so nothing changes there.
- The time in the queue does not count towards `timeout_secs`.
- If you press Ctrl-C, or the process that waits or checks is killed, the next one moves up at once.
  Whoever starts again is at the end of the queue, so give an agent's tool a timeout that is long
  enough for the queue as well.
- Checks that have all passed on the commit already do not wait.
- What a Finalizer tests by itself does not wait, nor does anything else that is run without
  `herdr-scrum`, such as the check commands that an agent runs itself in `shared` and `per-item`
  mode.
- A changed limit is for the checks that are started from then on.

### Checks of another machine

The checks of an item that is [at another machine](machines.md#what-another-machine-has-finished)
run there, in the worktree of its agent. Until its report has arrived, `item check` is refused
on the main machine and names the other one.

- The results come with the report and count for its commit. The main machine does not repeat
  what has passed, and the details and `item show` say where it ran: `check passed on mini`.
- What has failed there, or did not run, runs on the main machine as for any other item.
- If the merge brings in new commits, the finalizer tests again, as always.

## Agent review

`item review start` adds an independent reviewer for a Review item. It runs in its own
pane (never the implementing agent), receives a read-only brief with the acceptance
criteria and a one-time token, and ends by calling `item review finish` with `approved`
or `rejected`. An approval marks the card `agent approved` but leaves it in Review for
the human, unless [`[review] auto_done`](#automatic-acceptance) accepts it. A rejection
leaves the note on the item and also keeps it in Review; return it with [`item
rework`](#rework). [Automatic Review](#automatic-review) starts Reviewers by itself and
returns what they reject.

`[review] agent` selects the reviewer kind pre-selected by the TUI `v` form and `item
review start`; it falls back to `default_agent_kind`, then `claude`, and the dropdown
can still override it per review.

```toml
[review]
agent = "codex"     # default reviewer; falls back to default_agent_kind, then claude
# fallback_agent = "pi"  # who reviews while Codex is short of its quota; default: nobody
auto = false        # true: check, review and return reported items without you (Automatic Review)
max_rework = 2      # how often in a row Automatic Review may return an item
auto_done = false   # true: accept what a Reviewer approves without you (Automatic Acceptance)
```

### <a id="fallback"></a>When Codex is short of its quota

With `fallback_agent` set, the quota of Codex is looked up each time a Reviewer starts. If
90% or more of its 5-hour or its weekly quota is used, or it cannot work any more, the
fallback reviews this time. Once the quota is renewed, the next review is by Codex again;
you change nothing. A board can have its own `fallback_agent` under
`[boards.<slug>.review]`; `""` turns it off there.

- If the quota runs out during an [automatic review](#automatic-review), that round is
  cancelled, and the fallback reviews the same commit at once. You are not notified, and it
  does not count as a Rework. This happens once: if the fallback gives no verdict either,
  the item needs you. If the quota is there again by the time the board looks, for example
  after the computer slept for hours, the configured Reviewer reviews the same commit once
  more; if it gives no verdict again, the item needs you.
- A review that goes on is never handed back to Codex because its quota is renewed.
- If you choose an agent yourself, with `--agent` or in the form, that one reviews, whatever
  is left. `--agent-arg` counts as a choice too, because arguments are for one kind of agent.
- Looking it up uses nothing of the quota and takes about 3 seconds, 20 at most, in the tab
  that starts the Reviewer. The board and other reviews do not wait. If it cannot be looked
  up, because Codex is not installed, not logged in, too old or too slow, the last shortage
  that a review recorded decides; every board counts, because the quota belongs to the
  account. While the renewal it names has not passed, the quota still counts as used up and
  the fallback reviews; once that time has passed, or if no review has ever recorded one,
  Codex reviews as before. After a Reviewer of an automatic review stops without a verdict,
  the same judgement applies when the quota cannot be looked up: while the recorded renewal
  has not passed, the fallback reviews the same commit, once as above; otherwise the item
  needs you.
- `item show`, `item review show`, the details and the history say which kind of agent
  reviews, and for the fallback why and when the quota is renewed. `herdr-scrum doctor` says
  who would review now.
- Only the numbers of the window that is short are recorded, and nothing about your account.

Only Codex can tell its quota so far. With another `agent`, `fallback_agent` has no effect,
which `doctor` points out.

### What a Reviewer rejects

The brief says what is worth sending the item back for. The reviewer rejects it if

- an acceptance criterion or a Definition of Done entry is not met in situations that
  really occur,
- a defect causes wrong results, a crash, lost data or a security problem,
- the change broke existing behaviour,
- the evidence for this is missing, or
- in `worktree` mode, the implementation depends on uncommitted changes.

Everything else, such as a rare combination of circumstances, wording or style, does not
stop an approval. What of it is worth handling later the reviewer records as a
[follow-up](#follow-ups), and you decide whether it becomes an item of its own. `item
show` and the TUI details show it, and the whole note. A limitation that the agent admits
in its [Completion Report](#completion-report) is judged by the same bar. After a
[Rework](#rework) the brief lists why the item was returned since it was last accepted, by
you or by Automatic Review. The reviewer checks these reasons first, and rejects the item
if one of yours is not resolved.

In `worktree` mode with `[finalize] agent` set, the brief also says that a conflict with the
Base Branch is no reason to reject, and neither is a branch that is behind it. The finalizer
deals with both [after the acceptance](#accept-and-merge). Without one, or in `shared` and
`per-item` mode, nobody would, so the brief leaves this out.

### Acceptance criteria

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

<a id="changed-criteria"></a>Anybody can [edit an item](commands.md#edit-items) while it is being
worked on, also the agent whose work is judged by its criteria. If the acceptance criteria or the
description have changed since the work began, the brief also has the text from before, and says
when it was changed and whether a human or an agent did it. Your changes count as they are. A change
by an agent needs a reason that the reviewer can verify. If it made a requirement weaker without
one, the reviewer judges the work by the earlier text. The work begins when the item is started or
moved to In Progress, or dispatched to another machine. An item that comes back from Blocked or is
returned for Rework goes on with the same work, so the change stays in the brief. A change by an
agent stays until the item is accepted, also if the item goes back to Ready and is started again. A
change by you stays while the work goes on: beginning it anew after Ready drops it, as does an
acceptance. Once the item has been accepted, what was changed before no longer counts when it is
opened again. A text that is again as it was when the work began is left out.

### Review rounds

The token is never printed by `--json` or `item review show`. A pending review is
cancelled when the item leaves Review or when the reviewer exits without a verdict. A
round belongs to one Review visit: leaving Review supersedes the verdict, so an item
that goes back through Ready/In Progress for rework does not show the previous rejection
again when it returns to Review. Earlier rounds remain in `item review show` history.

### Cancel a review or a merge

While a review goes on, `v` shows the Reviewer and for how long it has been at work;
while a merge goes on, `d` does the same for the finalizer. From there `f` goes to the
agent, and `c` cancels the review or merge once you have confirmed it with `y`, as
`item review cancel` and `item finalize cancel` do. The item stays in Review, where you
can have it reviewed again, accept it or return it right away; Automatic Review leaves
it to you. If the review or merge ends while the dialog is open, nothing is cancelled.
An item that [waits to be merged](#one-merge-at-a-time) leaves the queue in the same way.

## Rework

`item rework KEY "reason"` returns an item from Review in one step: it moves the
item to In Progress, tells the Developer Agent why, and keeps the whole reason in
the item's history as a `rework_requested` event. `--from-file FILE` reads the
reason from a file, `-` from stdin.

- If the item's agent is still running and can be confirmed as the same one (see
  [Send a message to an agent](working-with-agents.md#send-a-message-to-an-agent)), it gets the
  reason as a message.
- If it is gone, or another agent has its name or pane and nothing confirms that it is the
  same one, a new agent starts where the work is; in `worktree` mode that is the same
  worktree. Its brief lists every reason so far. `--agent` and `--agent-arg` choose the
  agent, as for `item start`. When another agent had its name or pane, the command and the
  board say why the new one gets the reason.
- If it is Waiting for Approval, nothing happens: answer it first, then return
  the item again. A second agent would work on the same files.

An item that [another machine](machines.md#return-an-item-for-rework) has worked on goes back there,
and the same happens on that computer.

[Automatic Review](#automatic-review) returns items in the same way, as an
`auto_rework_requested` event. If the reason is a [failed merge](#unmerged), the event
and the message to the agent say so.

Every Rework records in the event's `payload_json` how it came about: `review` when the
Reviewer rejected the item (with the kind of the Reviewer agent), `checks` when the checks
failed, `merge` when its merge failed, or `human` when you returned it. The
[card and the details](board.md#cards) and `item show` show it, and the board of another
machine shows the same record from its copy. With `item show --json`, `rework` is the latest
return since the item was last accepted, or `null`: `at`, `by` (the kind of the Reviewer
agent, `checks`, `finalizer`, `human`, or `reviewer` when the kind of the Reviewer is not
known), `kind` (`review`, `checks`, `merge`, `human`), `reason` and `count`, how many returns
there were since then. A record from an older version has no kind and is shown as returned
only; nothing is guessed from its reason. Moving an item back to In Progress with `item move`
is not a Rework.

The item also stays in Review while a review or finalize is pending (unless
[Automatic Review](#automatic-review) stopped without a verdict or the
[finalizer](#when-a-finalizer-stops-without-a-result) without a result), and when the reason
cannot be delivered or the new agent does not start. An open dependency
stops a Rework like it stops a start; in the CLI, `--force` skips that check.

In the TUI, `w` on a Review item opens a form with a draft of the reason: what the
Reviewer said, with the unmet Definition of Done entries, which checks failed, or why the
merge failed, whichever came last. Type to add to it, click it to change it in the [text
box](board.md#the-text-box) or press Enter to edit it in `$EDITOR`, then press Tab and Enter to
send it. If sending fails, the next `w` brings your
text back. Moving the item to In Progress with `m` still only changes the status.

## Accept and merge

**Done must be accepted from Review**, by you unless [`[review]
auto_done`](#automatic-acceptance) is on; the TUI `d` key opens a confirmation dialog,
which `j` / `k` scroll if it does not fit. When the item cannot be accepted as it is, the
reason stays at the top of that dialog, in the error colour, so it is seen in a window of
only a few rows too.

When `[finalize] agent` is set, accepting a Review item starts a finalizer
agent instead of moving it immediately, or puts the item in the [merge
queue](#one-merge-at-a-time) while another one is being merged. In the item's
worktree, the agent merges the item's Base Branch into its branch and runs the
tests, then calls `item finalize finish`. It does not test if the merge brings in nothing new and every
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
- If it got new commits since the agent merged it, for example your own, `finish`
  changes nothing and has the agent merge and test again.
- <a id="only-what-was-accepted"></a>Only what was accepted is merged: the commit that the item's
  branch was on when you accepted it, before its checks ran, or the one that a Reviewer has approved
  if nobody else has accepted the item. If the branch has got more commits since then, `finish`
  merges nothing, and the item stays in Review. The reason names the new commits. Look at them and
  accept the item again; with Automatic Review on, [they are reviewed](#reported-during-a-merge) once
  the agent has reported them. Merge commits do not count, because the finalizer makes such commits
  when it brings in the Base Branch and resolves conflicts. What a merge brings in from elsewhere
  does count. An item that was accepted before herdr-scrum kept a record of that commit has to be
  accepted once more.
- <a id="extra-changes"></a>If such a merge commit also changes files that had no conflict, it is
  merged all the same, and you can see which files these are. `finish` makes every merge commit
  since the acceptance again in memory and compares the two. What differs is often in order: a
  migration got another number, or code follows a rename on the other side. So nothing waits for you,
  and you are not notified. The history of the item names the commit, up to eight of the files and
  how many more there are, and the command that shows them, such as
  `git -C ~/demo show --remerge-diff 1a2b3c4d5e6f`. That also shows how the conflicts were resolved,
  which are not listed. The details have the files under `Extra Changes`; `item finalize finish`,
  `item finalize show` and `item show` print them too, with `--json` in `extra_changes`. This needs
  [Git 2.38 or newer](machines.md#supported-systems); without it, or if Git fails or takes longer
  than 5 seconds, the item is merged as usual.
- A checkout that is on the Base Branch, usually the main one, is
  fast-forwarded. If that would overwrite uncommitted or ignored files, nothing
  moves, they stay as they are and the finalize fails. Checkouts on other
  branches are not touched.
- If `finish` is interrupted after it has moved the Base Branch, for example because the
  computer goes off, the merge stays. Have the finalizer run `finish` again, or accept the item
  again: nothing is merged twice, and the rest is done, also if the worktree is gone already or
  you have unlinked the item. If its branch is checked out in another directory by then, that
  checkout stays with all its files, and so does the branch.
- If `finish` is interrupted before that, nothing is merged, and the item's worktree may be on a
  detached HEAD. An item is never Done because of that: as long as its branch has commits that
  the Base Branch lacks and is not checked out in the item's worktree, accepting is refused and
  the item stays in Review. The same goes if you have removed the worktree or deleted its
  directory. The refusal has the command that brings the worktree back; run it, then accept the
  item again. An item without a branch, or without new commits on it, is accepted as usual. If you
  have merged the work in another way, such as a squashed commit, accept it with `--force`.
- <a id="own-worktree"></a>Only the worktree that the board has created for the item is merged from
  and removed. If you have checked out the item's branch in a directory of your own instead, or in
  the main checkout, accepting is refused while the branch is not merged, and nothing happens in
  that directory. The command in the refusal gets the branch back into the item's worktree: your
  directory keeps all its files and stays at the same commit, on a detached HEAD, and the main
  checkout switches to the Base Branch.

  The board knows its worktree by the path that it records when it creates it. An item that an older
  version has started, or that comes from a backup, has no such record. Its worktree is then the one
  in exactly the directory in which Herdr creates it: `<repository>/<branch>` below the `directory`
  under `[worktrees]` in Herdr's settings. If you have changed that since, accepting is refused, and
  the command in the refusal opens a new worktree for the branch there.

  If there is no record that the board has started the item, for example because you have worked on
  it in a worktree that you have created, the work is yours. Nothing is merged or removed, and the
  refusal has the command with which you merge the branch yourself. Then accept the item again.
- If the directory of the board's repository is not there, for example because its disk is not
  mounted, nobody can tell what is merged. An item that was started on a branch then stays in
  Review, and the refusal names the directory; accept the item again once it is back.

The finalizer runs after your acceptance, or after an approval that `auto_done` accepts. It
never decides that itself; it only performs the tests, merge and cleanup that follow.

```toml
[finalize]
# agent = "claude"   # unset: Done is immediate; set: test/merge/cleanup before Done
# merge_args = ["--no-ff"]  # default; for the `git merge` into the Base Branch
# prepare_ahead = true      # default false; see "Prepare the next merge ahead"
```

`merge_args` cannot influence how conflicts are resolved, because the agent does
that before, on the item's branch. `--squash` and `--no-commit` do not work: the
item's branch has to be merged for real.

`item move ... done --force` bypasses the gate, and bulk Done is rejected while the gate
is enabled. The TUI `d` confirmation runs the same background flow; cards show
`merge queue` / `finalizing` / `finalize failed` / `⚠ needs you`.

The Reviewer, the checks and the Finalizer of an item with a worktree run in tabs of [the item's
own workspace](working-with-agents.md#one-workspace-per-item), which opens again if you have
closed it. In `per-item` mode, the checks and the Finalizer are in the workspace of the agent,
or in the board's shared one if that is closed. If a merge was interrupted after it had removed
the worktree, the Finalizer that finishes it is in the workspace of the repository, also if you
have the item's branch checked out elsewhere. A `worktree` item's workspace closes as soon as
the item is Done, and a finalizer in it closes too; what it reported stays in the item's event
history. What these agents have left in the background [ends as
well](working-with-agents.md#programs-that-an-agent-leaves-running).

### One merge at a time

A board merges one item at a time. What is accepted in the meantime waits in the merge
queue, in the order in which it was accepted, and follows by itself. It makes no
difference whether you accepted it or [`auto_done`](#automatic-acceptance) did. So each
item is merged and tested on top of the ones before it, and does not have to start over
because another one was faster.

- The details, `item show` and `item finalize show` say `queued to be merged · 2 ahead`, or
  `· next`. The card has less room and says `merge queue · 2 ahead`. In `--json` the round has
  the `state` `queued`, and `ahead` is the number of items before it. The item stays in
  Review, but it is not [your turn](board.md#your-turn) and you are not notified.
- The next item follows when a merge is done, has failed or was cancelled. A merge that
  waits for you gives up its place as well: its finalizer has [stopped without a
  result](#when-a-finalizer-stops-without-a-result), [waits for an
  approval](working-with-agents.md#when-an-agent-waits-for-you-in-review) or is gone. It
  can go on later all the same; `finish` then checks for new commits as always.
  A finalizer that only [waits for its tests](#finalizer-tests) keeps the place.
- To take an item out of the queue, press `d` on it, then `c` and `y`, or run `item finalize
  cancel`. It stays in Review, and the merge that is under way goes on. `item review cancel`
  does the same for an item that `auto_done` accepted. It does not take back what you
  accepted yourself: it fails and names `item finalize cancel`. An item also leaves the
  queue when you return, move or archive it, when you ask for another review, and when its
  agent reports again.
- What you accepted is merged when its turn comes, unless it has got [new
  commits](#only-what-was-accepted) by then: then no finalizer starts, and the item stays in Review.
  What `auto_done` accepted is [checked again](#automatic-acceptance) first.
- If its finalizer does not start, the item stays in Review with the reason in its history,
  you are [told once](facilitator-and-notifications.md#notifications), and the one behind it
  follows.
- No board has to be open for this, and closing Herdr or restarting the computer does not
  change the queue. The command that ends a merge starts the next one, in a Herdr tab next
  to the item's work, which closes by itself. If the sandbox of the finalizer keeps that
  command from Herdr, the next sync does it.
- Boards do not wait for each other, and items without a branch to merge, in `shared` and
  `per-item` mode, do not queue. With several Herdr sessions, see [where an item is
  merged](working-with-agents.md#several-herdr-sessions).

### Prepare the next merge ahead

In a crowd, nearly all the time of a merge goes into building and testing. With this setting
the next item uses the time in which it would only wait:

```toml
[finalize]
prepare_ahead = true  # default: false; a board can have its own value
```

As soon as the tests of one merge run, a second finalizer merges the next item with the
commit of the first one and tests the result. If the first item is merged, and the Base
Branch has nothing else that is new, the next item is merged right after it, without a
build or a test. Items are still merged one at a time and in the same order, and only one
item is prepared ahead.

- The card, the details and `item show` say how far it is: `preparing ahead`, and then
  `prepared ahead · waits until S-1 is merged`. In `--json` the round stays `queued`, and
  `prepared_ahead` has the `state` (`starting`, `preparing`, `ready` or `failed`), the `agent`,
  and in `after` the item that is merged first.
- The first item may fail, be cancelled or be returned, its Finalizer may stop without a
  result or wait for you, or the Base Branch may get other commits. Then what was prepared
  does not count, and the next item is merged as without this setting. The history says why
  (`prepared_ahead_void`): when the first item was not merged, it names that item, as in
  `S-1 was not merged`; `main has new commits` is written only when the Base Branch really got
  commits that the first item did not bring.
- Commits of the first item never get onto the branch of the next one: it is prepared in a
  checkout of its own, next to its worktree, with `-ahead-` in the name. The branch and the
  worktree stay as you accepted them. The checkout is removed when it is not needed any more:
  its name ends in `.removed` until all files are deleted, in the background and also if the tab
  closes in which that has begun. If something is left, for example after a restart of the
  computer, the next sync goes on with it. What cannot be deleted, because another user has
  written it for example, is tried again once an hour.
- A conflict or a failed test in the preparation counts only once the first item is merged,
  because it may be the fault of that one. You are not told before, and neither if the
  finalizer stops or asks something: that is up to you when it is the turn of the item.
- What `auto_done` accepted is still [checked again](#automatic-acceptance) when its turn
  comes. An item that you return, move or take out of the queue is no longer prepared.
- The price is a second build and test run at the same time, a new checkout that is built from
  scratch, and the tokens of a finalizer whose work may not count. The checkout is [prepared
  like a worktree](working-with-agents.md#prepare-a-worktree).

### The item's branch

The item's branch is only deleted while it is exactly what was tested and merged,
whatever the main checkout is on. If it is checked out in another worktree, it stays and
`finish` prints a warning; the item is Done all the same. If it has got [a newer
commit](#only-what-was-accepted), the item is not Done. An item that gets to Done without a merge keeps its branch: with `--force`,
or on a board without a finalizer. On such a board, [queued
items](working-with-agents.md#items-that-start-by-themselves) that depend on it wait until you
have merged it. When you reopen an item whose branch is gone,
its next start cuts a new one from the current Base Branch.

### When a finalizer stops without a result

A finalizer can also end its turn without a result, because it has a question or forgot
to record one. The card then says `⚠ needs you` instead of `finalizing`, the details and
`item show` say which finalizer it is, and with `notifications.enabled` you are [told
once](facilitator-and-notifications.md#notifications). It makes no difference whether you or
[`auto_done`](#automatic-acceptance) accepted the item. You can:

- answer it in its tab (`f` goes there). It goes on, the card says `finalizing` again, and
  its result counts as if it had not stopped. You are told again if it stops again.
- go on without it: accept the item again, return it or ask for another review. There is
  no need for `item finalize cancel`. That ends the old merge, and a result that comes
  later changes nothing.

A finalizer that has just got its brief is given 20 seconds to begin.

<a id="finalizer-tests"></a>A finalizer that starts its tests in the background and ends its
turn until they are through has not stopped. The card still says `finalizing`, it is not your
turn, and the next item does not begin. For the board to know that, the brief has the finalizer
run each test like this:

```bash
herdr-scrum --board demo item finalize test S-1 --token ... -- cargo test
```

The command prints and returns what the test does.

- Once the test has ended, the finalizer has a minute to go on. If it is still at rest then, it
  has stopped. A test whose process was killed, or that ended with the computer, counts as
  ended.
- A finalizer that waits for an approval or is gone gives up its place at once, even if a test
  still runs. A question that it only writes in its tab is noticed when the test has ended.
- Only what runs like this counts, and an [`item check`](#item-check) of the item. A server that
  the finalizer or a test leaves running does not keep the queue waiting. A test that takes
  longer than `[agent_tests] max_mins` (an hour by default; see [Commands that an agent waits
  for](working-with-agents.md#item-test)) does not either: you are told as above, and the test
  itself goes on.

## Automatic Review

With `auto = true` under `[review]`, or under `[boards.<slug>.review]` for one
board, an item takes care of itself between its report and your acceptance. Moving
it to Review, by its agent's [Completion Report](#completion-report) or by you,
starts this:

1. The checks of the Definition of Done run in a Herdr tab next to the item's work,
   where you can watch them. Without any, or with `enforce = "off"`, this step is
   skipped.
2. A Reviewer (`[review] agent`, or the [fallback](#fallback)) judges the item, as after
   `item review start`. If a
   check failed, `enforce = "warn"` leaves it to the Reviewer, whose brief has the
   results; with `block` the item goes straight back.
3. If the Reviewer approves, the item waits in Review for you, with what is worth handling
   later as [follow-ups](#follow-ups). If it rejects, the item goes back for
   [Rework](#rework) with the Reviewer's note, and starts over with the next report. With
   `auto_done` on, an approved item is [accepted without you](#automatic-acceptance)
   instead.

It stops and leaves the item in Review when it needs you. The card then says `⚠ needs
you`, `item show` and the top of the details say why, and with
`notifications.enabled` you are [told once](facilitator-and-notifications.md#notifications):

- The item was not accepted, or [could not be merged](#unmerged) without a change to it,
  and has already been returned `max_rework` times in a row (default 2; 0 never returns
  one). When you return it yourself with `item rework`, the count starts again.
- The agent reported again without a new commit since the Rework. The same work is not
  judged twice. Outside of `worktree` mode agents are not told to commit, so there
  uncommitted changes count as new work.
- The Reviewer exited or stopped without a verdict. No other one is started, unless its
  [quota is used up](#fallback) or was there again when the board checked it, and it does not
  count as a Rework. If it only had a question, answer it: its verdict still counts. Or go on without it: return the item, accept it or ask for another review.
  That cancels the old review, and a verdict that comes later changes nothing.
- The checks were interrupted, no Reviewer could be started, or the item could not be
  returned, for example because its agent is Waiting for Approval.
- The item's branch [has no worktree](#gone-worktree). Open it again with the command in the
  reason. Then review, accept or return the item yourself, or report it once more to start
  over.
- The Reviewer
  [has a question at its start](working-with-agents.md#when-an-agent-asks-something-at-its-start).
  The card then says so instead: `⚠ codex waits for you in demo: f, then v` (with the default
  keys; `[keys]` bindings show instead, and an action without a key is named as `no key`).

Good to know:

- An item whose agent only stopped, without a report, is left alone: the agent may just
  have a question.
- <a id="reviewer-tests"></a>A Reviewer that starts its tests in the background and ends its
  turn until they are through has not stopped, and the item is still being reviewed. For that,
  its brief has it run each test with `item review test S-1 --token ... -- cargo test`. The
  rules are the same as [for the tests of a finalizer](#finalizer-tests): it has a minute to go
  on after the test, a test counts for `[agent_tests] max_mins` at most (an hour by default), and
  a Reviewer that waits for an approval or is gone needs you at once.
- The sandbox of an agent or a Reviewer may keep it from reaching Herdr. The next sync,
  which the event hook, the TUI and `sync` all do, then takes the next step.
- If a process is killed or the computer restarts in between, the next sync goes on with what
  there is by then, also if the agent's report is on record and nothing has begun after it. A Reviewer that is at work already keeps the item, and its verdict counts, so
  that a commit is not reviewed twice. Only if nobody can tell whether there is a Reviewer does
  the item need you.
- <a id="reported-during-a-merge"></a>An agent may report once more while its item is being
  merged. No review starts then, because the finalizer has the checkout for itself, and the
  agent is told that Automatic Review looks for new commits after that:
  - If there are any, they are not merged, whether you or `auto_done` has accepted the item:
    `finish` fails and names them. Once the finalizer is through, the item is checked and
    reviewed with them, and then accepted as usual. You are not told that the merge failed.
  - It does not matter when the report comes. `finish` refuses new commits also if nobody has
    reported them yet. You are then told, and can accept the item again once you have looked at
    them; if the agent reports them first, they are reviewed.
  - New commits can even come while `finish` runs. If the accepted work is in the Base Branch by
    then, it stays there, and the item stays in Review for the rest instead of going to Done. If
    its worktree is gone already as well, the reason has the command that brings it back.
  - If there are none, for example because the agent has only corrected its summary, the merge goes
    on as if nothing had happened.
  - If you cancel the merge, the review waits until the finalizer has ended its turn or is gone, also
    if the agent reports only after that. If you accept the item again before that, you accept what was reported as well.
  - If the item [goes back to its agent](#unmerged) because it cannot be merged, it is reviewed
    after the next report.
- A tab closes once it is done. One with failed checks, or in which something else went
  wrong, stays open until the item leaves Review or is reported again.
- An item whose checks are running or [queued](#check-queue) cannot be accepted, except with
  `--force` in the CLI.
  If their tab is closed before the end, the card says `checks interrupted`.
- After an `item review start` of your own, a rejection waits for you, and so does a
  Reviewer that stops, also when its quota is used up.
- With `auto_done` on as well, an approved item does not wait for you either, see
  [Automatic Acceptance](#automatic-acceptance).
- `doctor` names the boards that have `auto = true` and no Definition of Done checks to run
  before the Reviewer. Archived boards and boards joined from another machine do not count.

<a id="item-check"></a>`item check S-1` runs the checks of an item that is In Progress or
in Review in your own terminal, also with `auto` off, and exits with an error if one fails:

- It stops at the first check that fails, also when it times out or cannot run; the checks
  after it do not run. The output names the checks that did not run and the one that stopped
  them, and gives the command with `--all`, which runs every check so that one run shows all
  failures. A check that did not run has no result: it counts neither as passed nor as
  failed; `item show` and the details show it as unverified `[ ]`, and `item show --json` has
  `check_passed: null`. `item check --json` lists the checks that did not run in `not_run`.
  The total on the last line of the output and the total in the item's history count them as
  well, and the history note ends with how many there were, such as `2/6 DoD checks passed on
  1a2b3c4; failed: clippy; not run: 3`. A run in which every check ran reads as before.
- What the board itself runs always goes through every check, so that the item goes back to
  its agent with all the reasons at once: the checks of Automatic Review (`item check KEY
  --round ID`) and those that accepting an item still does.
- In `worktree` mode the [task brief](working-with-agents.md#the-task-brief) has the agent
  run it once, on its last commit. When the agent then reports, only the checks that have
  not passed on that commit run. If all have, a Reviewer follows at once.
- The results are for a commit. If the checkout has uncommitted changes, new files
  included, the command says that they will not count after the report.
- With a limit, it may first wait in the [Check Queue](#check-queue). It then says how many are
  ahead.
- If the agent reports while the command still runs, Automatic Review waits for that run
  instead of starting another one. Should it be stopped before the end, the checks run
  again in a tab. A report of another commit gets a run of its own, after the current one.
- If the item is moved away while the command runs, or reported on another commit, there is
  no result. The command then exits with an error as well, even if every check has passed,
  and says why and what to do next.
- In Review nothing follows from the result, unless Automatic Review was still waiting for
  the checks: then it goes on with yours.
- If the item is Blocked only because its agent had to get your approval for this command, the
  checks go through and the item is In Progress again. The badges follow at once.

## Automatic Acceptance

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
0003](adr/0003-an-approval-can-accept-and-merge.md) has the reasons and the price.
[Pushing](#push-what-is-merged) is still up to you, and so is starting the next item. `doctor`
shows for which boards it is on.

- Only what was reviewed is accepted. With a new commit since the review, or uncommitted
  changes in the checkout, the item waits for you, and the finalizer may add nothing but
  merges with the Base Branch. New files count as changes, whatever
  `status.showUntrackedFiles` says. In `shared` and `per-item` mode items share a
  checkout, so changes that belong to another item count too; `worktree` mode avoids
  that. While the repository has no commit at all, every item waits for you. An item in the
  [merge queue](#one-merge-at-a-time) is checked once more when its turn comes, and stays in
  Review with the reason if something has changed.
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
  permission, or the finalizer
  [stops without a result](#when-a-finalizer-stops-without-a-result), it stays in Review
  and you are [told once](facilitator-and-notifications.md#notifications) why. Nothing is
  tried again; go on with `d`, `w` or another review.
- You come first. Until it is accepted you can accept or return the item yourself, or
  keep it in Review with `item review cancel`. That also works while an item that
  `auto_done` accepted waits in the merge queue; for one that you accepted, [use `item
  finalize cancel`](#one-merge-at-a-time). On the board it is `d` and then `c` for both.
  Once the finalizer has started, `item review cancel` refuses, and `item finalize cancel`
  stops the merge. After a failed merge you can do the same until the item is back with its
  agent. With `auto` on, a new report starts another review, or during a merge [after
  that](#reported-during-a-merge).
- What was approved before you turned `auto_done` on still waits for you.
- With `auto` off it applies to the reviews that you start with `v` or `item review
  start`.
- It runs in a Herdr tab, as the other steps do. If the Reviewer's sandbox cannot reach
  Herdr, the next sync opens the tab.
- The history (`auto_accepted`), `item show` and the details say that an item was
  accepted automatically, and which commit had been approved.

## Push what is merged

Merged work is only in the Base Branch of this computer. Nothing pushes it by itself, neither the
board nor an agent; [ADR 0007](adr/0007-a-human-confirms-every-push.md) says why. When you want
it on GitHub or another remote, press `>` [on the board](#push-from-the-board), or run:

```bash
herdr-scrum push             # show what is missing there, ask once, push
herdr-scrum push --dry-run   # only show it
herdr-scrum push --yes       # do not ask
```

It asks the remote where the branch is, and lists how many commits are missing there, which items
they belong to, and which branch of which remote they go to:

```text
board: my-repo
from:  main, at 80fc2be
to:    main on origin (github.com:me/my-repo.git), at 1a2b3c4 there

5 commits, with the work of 2 items:
  S-12 Retry failed uploads
  S-14 Show the order number

Push 5 commits to origin/main? [y/N]
```

- Exactly the commit that it shows is pushed. What is merged while you read stays here, and the
  end of the output says how much that is. Tags do not go along.
- Nothing is ever forced. If the remote has commits that the Base Branch lacks, nothing is pushed,
  and the command to merge them is shown. It does not merge them itself.
- Where to push is up to Git: the `pushRemote` of the Base Branch, or its upstream. If neither is
  set, the command that sets it is shown.
- If the remote has a `pushurl` of its own, it asks that address where the branch is, not the
  address it fetches from. Git pushes to all of its push addresses; with several, the first one is
  the one compared with, and the output says so.
- If the remote branch has commits that the Base Branch lacks, the command that merges them uses
  the address that was asked. The user name of an `ssh` address, as in `git@host:path` or
  `ssh://git@host/path`, stays in the command because the remote needs it; user names and passwords
  of other addresses, such as `https`, are never shown.
- Your `pre-push` hook runs as always. You see its output, and it can refuse the push.
- Without a terminal, as in a script, it pushes only with `--yes`. An agent may run it only if you
  have asked for the push.
- It works on the [main machine](machines.md#share-a-board) of the board only.

An item also counts if you have merged its branch by hand. One that you squashed is not
recognised, but its commits are counted. The history of each item says who pushed it, when, to
which branch and up to which commit. With `--json` you get the same for a script; `pushed` says
whether anything was pushed, and `left` what was merged meanwhile.

<a id="push-password"></a>Git does not ask for a password, so that the command never waits for an
answer that nobody gives. If a key of `ssh` has a passphrase, run `ssh-add` first. For an `https`
address, have a [credential helper](https://git-scm.com/docs/gitcredentials) keep the password, or
run `GIT_TERMINAL_PROMPT=1 herdr-scrum push` in a terminal. If you have set `GIT_SSH_COMMAND`,
`GIT_SSH` or `core.sshCommand`, that is used as it is. The remote gets a minute to answer, and the
push with your hook 30 minutes. If it fails, you see what Git says, but without the user name and
the password if the address has them. The advice about a password follows only when Git could not
log in. When your `pre-push` hook or the remote refuses the push, you see what Git says and nothing
more. To tell the two apart, herdr-scrum asks Git again with `--dry-run --no-verify` in English
(`LC_ALL=C`) when Git ends with status 128: nothing arrives then, your hook does not run, and the
hook of the push itself keeps the environment that you gave it.

### Push from the board

The lower border of the header says how much is not pushed yet, such as `3 items not pushed (>)`; it
counts the commits if no item was merged with them. The number comes from what Git on this computer
knows of the remote, without asking it, and counts against the same address that `herdr-scrum push`
asks: the first push address when the remote has a `pushurl` of its own. So if you have pushed from
another computer, it is only right after the next question or `git fetch`. A question changes nothing
but the branches of the remote below `refs/remotes/`: if you have set Git to fetch a branch to a tag
or to another place, that stays as it is. When pushes go to another address than fetches, what a
question or a push learns of that address is kept below `refs/scrum/pushed/`, and a `git fetch` from
the fetch address does not change it. A question that finds no branch at the push address records
that as well; every commit merged into the Base Branch then counts as unpushed. Nothing kept there
holds a password, and the record belongs to the address as a command names it: the user name of an
`ssh` address counts as part of it, so changing only that user name hides the old number until the
new address is asked. Until a question or a push has learned where the branch is at that push
address, the number is not shown instead of being counted from the fetch address. The number is
also not there if Git does not say where to push, and on
[the board of another machine](machines.md#open-a-board-on-another-machine).

Press `>` or click it once. The board asks the remote what it lacks, and then shows the same as the
command: where it goes, how many commits, and which items. **Cancel** is chosen, so `Enter` pushes
nothing. To push, press `y`, or choose **Push** with `Tab` and press `Enter`. Without a keyboard, tap
**Push** twice: the first tap chooses it, and there is no hurry with the second one.

If the text does not fit, its upper border has four buttons: `[ ▲ ]` and `[ ▼ ]` turn a page with each
click or tap, `[▲▲]` goes to the beginning and `[▼▼]` to the end. PageUp/PageDown and Home/End do the
same, and `↑`/`↓` and the wheel scroll by lines.

The reason of a failure also has a scroll bar, on the right side of the frame. Tap it in the middle,
and you are in the middle of the text, which the border says in percent if it is long. Each further
tap in the same place goes on by a tenth of the way to the next place of the bar.

The push goes on in the background while you use the board, and is done to its end if you close the
board or its pane. The header says `pushing…` meanwhile, and the line above the columns what has come
of it. If the push window is open when the push ends, it stays and shows the result: how many
commits were pushed and where, and whether anything merged meanwhile is not pushed yet; if nothing
is left, it says that the remote has all that is merged. A failure stays there as well and shows the
whole reason, as if `>` had opened it afterwards. `Esc` or `Enter`, or a click or tap on **Close**,
closes it. If several board windows have it open, each shows the same result, also after one of them
has closed it. After a failure, the header says `push failed`: `>` or a click there shows the whole
reason, with all that Git and your `pre-push` hook have written. Nothing of it is left out, however
long it is. It is kept until you close the reason or try again. **Try again** asks the remote again,
and you confirm what it lacks now. Once you close the reason, the header has the number again.

Everything above counts here as well, and nobody can be asked for a password while the board is on
the screen: if Git needs one, [have it kept](#push-password) or use the command.

## Follow-ups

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
