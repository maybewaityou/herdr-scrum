# The board

[← README](../README.md) · **English** | [简体中文](board.zh-CN.md)

## Open the board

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
before. Quitting the board takes you back to the pane where you pressed the shortcut, and zooms
it again if it was zoomed. If Herdr cannot move the pane, the shortcut takes you to
the board instead. When an item's tab or workspace is closed, for example after
its merge, a board in there moves to a tab of its own first.

## What the board shows

A board without any item says in its middle how to begin: `n` creates an item, `G` plans a
sprint with the [planner](sprints.md#sprint-planner) and `?` shows all keys. It names the
keys that you have set under `[keys]`, and is gone once the board has its first item.

The board opens with the **Current work**: every unfinished item, and the done
and cancelled items of the active sprint. It follows when a sprint closes or
starts, also from the CLI or another board. Between sprints it leaves out only
what finished sprints completed or cancelled, so a board that never uses sprints
shows every item. The header names the view.

`V` chooses what the board shows: **Current work**, **All items** or one sprint (newest
first). ↑/↓ selects, Enter switches, Esc or `q` closes. The board stays with your choice until
you choose again or start a sprint on it. Closed sprints are read-only.

### The header

The header says how much of the sprint is done, and how long it still runs: `12/40pt ·
3d left`. That is the active sprint, or the one you are viewing; for a past one it is
what it came to when it ended. The points are those of the burndown and of `sprint
close`: a cancelled item does not count, nor does an archived one unless it is done. A
sprint without any points counts its items instead, such as `3/5 items`. If the window
is too narrow for everything, the dates of the sprint go first, then the Product Goal,
and then the names of the board and the sprint.

`shared` after the name of the board means that you [share it with your other
machines](machines.md#share-a-board), and `shared, copy failed` that they do not get to see
its latest state. `read-only · main machine mac · 3s ago` means that the board [belongs to
another machine](machines.md#open-a-board-on-another-machine), here `mac`, and how old is what
you see. It is `editable` instead if `mac` [lets this computer change
it](machines.md#which-machines-may-change-a-board). In a window too narrow for both, that
label comes before the days left and is shortened if it must, such as `read-only · offline 5m`
or `editable · not updated`; a warning does not go away.

`3 items not pushed (>)` in the lower border, at the right, says how much is merged and not on the
remote yet. `>`, or one click there, asks whether to
[push it](review-and-merge.md#push-from-the-board). In a narrow window it is `↑3 (>)`.

### Columns

The Backlog column has the items that are not in a sprint yet. An item in the
active sprint stays there until it is Ready; its card says `this sprint`.

From top to bottom, the columns have:

- **Backlog**: the items by priority, and within a priority in the order that you set with `[`
  and `]`.
- **Ready**: what is [your turn](#your-turn) because its start failed, by priority as in Backlog,
  then what is being started, then the [start
  queue](working-with-agents.md#items-that-start-by-themselves), where what only waits for room
  comes before what also waits for other items or for a machine, and then what is not queued, as
  in Backlog.
- **In Progress** and **Blocked**: what is [your turn](#your-turn), then the rest, each with the
  item on top that has been in the column longest.
- **Review**: the item that is [being merged](review-and-merge.md#one-merge-at-a-time), what is
  your turn, the merge queue with the next one first, what is being checked or reviewed, or waits for
  its checks, with the one that began first on top, and then the rest by priority.
- **Done**: the items completed last on top.

An item that is returned from Review comes to the end of In Progress, because it counts from its
return. A card moves by itself as soon as its state changes, and the selection stays on the same
item. While an agent waits for an answer from you, the card is in Blocked, [also from
Review](working-with-agents.md#when-an-agent-waits-for-you-in-review). So the item that is being merged is always the first one in Review.

`[` and `]` move an item in Backlog. In Ready they move one whose start failed among the others
that are your turn, and one that is not queued among the others that are not. In In Progress,
Blocked, Review and Done, and on an item that is queued or being started, they change nothing and
say why.

A column that is too long for the screen has the number of items out of sight in its
lower border: `↑ 2  ↓ 13` means two above and thirteen below. It scrolls by whole cards,
and only when the selected card would leave the screen. A refresh keeps the same cards in
view and the same item selected; a column that is at its top stays there and shows what is
new. When you leave a column with `h` or `l` and return, the item you had selected there is
selected again, or one near it if it has left the column.

Press `z`, or double-click anywhere in a column, also on a card, to expand it. When this
column is the expanded one, a double click on a card opens its details, and one on the title,
frame or blank part restores all columns. The board then shows only that column and its two
neighbours: the columns on each side of it, or the two nearest when it is the first or the
last. The neighbours keep the width that a column has when none is expanded (the window
divided by the number of columns, including Cancelled and Archived when they are shown); the
expanded column takes the rest. For example, 120 columns with six columns give 20, 80 and 20. In a
[narrow window](#columns-in-a-narrow-window), there can be fewer neighbours. A
board with two or three columns keeps all of them, and one with a single column cannot be
expanded. The line above the columns names the hidden columns and their number of items,
such as `hidden: Backlog 3 · Ready 5 · Blocked 1`, after what the last action came to; where
it does not fit it gets shorter, and keeps Blocked if it has items.

While a column is expanded, `h` or `l` and ← or → go to the next column, also one that is
hidden, and expand it. A click anywhere in another column selects what is there and expands
that column instead; in the expanded column it only selects. The wheel scrolls the column
under the pointer and never changes the widths. When `y`, the filter or an item that changes
its status selects a card in a hidden column, that column is expanded, so the selected card
is never out of sight. The expanded column belongs to the open board and is not saved in the
config: closing the board or switching to another one restores all columns. It is the column
that is remembered and not its place, so it stays the same after `C` or `H`.

### Columns in a narrow window

Every column needs room for the longest key on the board and for the number of items in its title.
With keys such as `S-372` that is 9 cells, with the frame. As long as the window has this for every
column, it shows all of them; 80 cells are enough for six columns. In a narrower window, the board
shows only those that have room, next to each other and equally wide, and their titles also say
[which status it is](#what-a-narrow-column-shortens). Of six columns, that is four in 40 cells and
three in 34; in Chinese, whose characters are wider, it can be one less.

The selected column is always among them. They move only when the selection goes to a hidden
column, be it with `h` or `l`, `y`, the filter or a click, and only as far as it takes to show that
one, as a list scrolls. On the way back they stay until the selection leaves them at the other end.

`‹` on the left or `›` on the right of the columns means that there are more on that side. One click
there, at any height between the header and the footer, goes to the nearest of them, to the card
you had selected there. So taps alone lead to every column. The line above the columns names the
hidden ones and their number of items, in the same way as while a column [is expanded](#columns).

An expanded column has the room that two columns need here, or more. Beside it stay as many of its
two neighbours as still have room, which can be none. Then you get to the hidden columns with the
same keys and clicks, and the one you get to is expanded. When you restore the columns, those come
back that were there before, as long as the selected one is among them. A window without room for a
single column shows the selected one.

### Cards that change columns

When an item goes to another column, its card glides there on a flat curve, in a heavy border
and over everything else, for about half a second. Then it has a heavy bar on both sides and a
background of its own for a second, unlike the selected card and the marked ones. It makes no
difference who has moved the item: you, an agent, Automatic Review, another machine, or the main
machine of a board that is [shown here](machines.md#open-a-board-on-another-machine).

Nothing waits for that. The items, the selection, the keys and the mouse are at the new places
at once, and the place of the card stays free until it arrives. If several items move at the same
time, up to three cards glide, and the others are only highlighted where they are now. A card
that moves again on its way goes on from where it is. If one of its two places is out of sight,
because the column is scrolled or hidden, the card comes from the edge of that column or of the
screen, or goes there.

Cards are at their new places right away, without any of this, if something else has changed on
the screen as well: when the board opens or you come to it from another one, with another sprint,
filter, set of columns or window size, while an overlay is open, and after `$EDITOR` or a stay in
the background. Another order within a column does not count either.

`[ui] animations = false` turns it all off. That counts at once, without reopening the board.

### The light on a progress bar

While somebody is at work on an item, a short light moves over the [bar](#cards) on its card, from
left to right in about two seconds and then again. It goes over what is done and the step that is
being done, or over the whole bar if nobody has said how many steps there are. Nothing but the
colours changes. On a dark background the light is brighter than the bar, and on a light one it is
darker. With the theme `mono`, in GNU Screen, and in a terminal that does not say with `COLORTERM`
or `TERM` that it shows all colours, it only has two steps, and the bar uses colours of the
terminal's palette, so that the light can be seen with 256 or 16 colours too.

The light goes by what the card says, also on the board of [another
machine](machines.md#open-a-board-on-another-machine). It moves while the agent is `working`, and
while the checks, the review or the merge are under way or being started. It does not move

- while the item waits in the start, check or merge queue, also if it is [prepared
  ahead](review-and-merge.md#prepare-the-next-merge-ahead) there,
- while the card says that the agent or something else waits for you,
- when the agent has stopped or is gone, or nobody knows how it is,
- when the machine where the agent works is [offline](machines.md#while-a-machine-is-offline), and
- on the board of another machine, when no new copies of it come in.

The board is drawn ten times a second for this, but only while such a bar is on the screen and no
overlay covers it. `[ui] animations = false` turns the light off as well.

### Cards

A card shows what you need to scan the board; the details have the rest:

```
S-5 ◎ 5pt·P1·12m      key, marks, points, priority and time
  feature Sync as     kind and title, on at most two lines
  soon as an agen…
  ▣ mini              machine that the item is assigned to, or that has started it
  ⚠ needs you         what needs you comes first
  π pi · reviewing    what Review is doing or waits for now
  ✳ claude · working  its agent and what that is doing
  ━━━━━━━──── 3/5     how far it is, only in In Progress and Review
  diff: +131 -36      lines added and removed, only in Review
  due 12-31           checks, review, merge, due date
```

The selected card has `▸` before its key and a background as wide as the column. The
selected entry of a list in an overlay looks the same, with a background as wide as the
overlay.

The marks are `✓` for a marked item, `⛓` for one that waits for unfinished items, `◎` for one
that serves the Sprint Goal, `↩` for one that was returned for Rework, and for the
[difficulty](commands.md#difficulty) `▽` easy, `◐` medium and `▲` hard. An item whose
difficulty nobody has said has none of these three. The
details, the form for a new item and the preview of a sprint plan have the word next to the
mark, such as `◐ medium`. `?` explains all marks of the cards, also those of the machines and
the agents.

Before the title stands the [kind](commands.md#kind) of the item: `feature`, `fix`, `infra`,
`task`, `spike` or `improve`. All kinds have the same colour, which is not that of the title. In
Done, Cancelled and Archived the kind looks like the title. The details, the forms, the preview
of a sprint plan and the swimlanes use the same names.

The priority has a colour, the warmer the more urgent: red for `P1`, orange for `P2`, blue for
`P3`, cyan for `P4` and grey for `P5`. The points and the time next to it are always grey, and
so is the priority in Done, Cancelled and Archived. The details, the form for a new item and
the preview of a sprint plan use the same colours.

An item that is [assigned to a machine](commands.md#machines) has the name of it below its
title, also in Done; if the machine has an [alias](machines.md#machine-aliases), the card shows
that instead. One without a machine gets that name [when the main machine starts
it](machines.md#items-without-a-machine). Each machine has a colour of its own, which stays the same for as long
as the board has the same machines; only from the seventh machine on do some share one. None
of them is red, yellow or green, because these colours stand for states. You can also [choose the
colour of a machine yourself](machines.md#machine-colours), which changes none of the others. With a
[hub](machines.md#assign-items), the card adds `not registered` if there is no such machine,
and for how long it has been offline [while the item is being worked on
there](machines.md#while-a-machine-is-offline). `▣ mini · starting` is a Ready item [whose agent
is being started there](machines.md#start-an-item-on-another-machine). `▣ any → mini` is an item
in the start queue whose machine [the queue
chooses](machines.md#let-the-queue-choose-the-machine), and `mini` the one that it would be now.
An alias takes the place of the name wherever the board shows one to you, also here. The
details always say whether the machine is online, and write an alias with the real name beside
it, as `M6 主机 (next-m6)`.

An item that was returned for [Rework](review-and-merge.md#rework) and is being worked on again
has a red line below its machine, above its agent: `↩ returned · review`, `↩ returned · checks`,
`↩ returned · merge` or `↩ returned · by you`, and from the second return on
`↩ returned 2× · merge`. In Chinese it is `↩ 已退回 · 审核未通过`, `↩ 已退回 · 校验未通过`,
`↩ 已退回 · 合并失败`, `↩ 已退回 · 你退回的`, and `↩ 第 2 次退回 · 合并失败`. It is red like
`agent rejected`, not yellow, because the agent is working on the item again and nothing is asked
of you; it does not start the light on the progress bar. It stays in In Progress and Blocked while
the item is being worked on again, also once its agent has started and while it is Blocked, and it
is gone once the item is in Review again. An item that was moved back to In Progress with
`item move` has no such line. A record from before kinds were kept says only `↩ returned`
(`↩ 已退回`); nothing is guessed from its reason. In a narrow column the reason is left out
first, then the words get shorter, and the count is never cut.

In In Progress, Blocked and Review, a card names the kind of agent that works on the item:
`✳` claude, `⬡` codex, `π` pi, `Ω` omp, `✦` gemini and agy, and `◇` any other. The name is that
of the agent that was started last, also once its pane is closed, and on [another
machine](machines.md#open-a-board-on-another-machine) that shows the board. In Review it also
stays once the item has no link to that agent any more, for example because you returned the item
and the new agent did not start; the details then call it the `last agent`. For an item at another
machine it is the agent that you dispatched it with. The board has no record of an agent that was
linked with `item link` or started by an older version, so it only knows what Herdr says
as long as the pane is there. After the name comes what the agent is doing, if that is known. The
colour stands for that as well: green for `working`, yellow for `blocked`, which waits for you,
and for `checking`, which [waits for the
checks](working-with-agents.md#how-an-item-follows-its-agent), and grey for the rest. If the checks
have to wait, a line such as `check queue · 2 ahead` says [how many come
first](review-and-merge.md#check-queue). While a review goes on, a line such as `π pi · reviewing` names the agent
that reviews, which can be of another kind. In a narrow column the name and the status each have
a line of their own.

Right below what needs you, a card in Review says what it is doing or waiting for now: in the
Merge Queue `merge queue · 2 ahead` or `merge queue · next`, or `preparing ahead · after S-1` and
then `prepared ahead · waits for S-1` if it is [prepared
ahead](review-and-merge.md#prepare-the-next-merge-ahead), while it is being merged
`finalizing`, while a Reviewer is at work `π pi · reviewing`, while the checks run `checking`,
while the checks wait `check queue · 2 ahead`, and while a Reviewer or Finalizer is being started
`starting a Reviewer`, `starting a Finalizer`, `reviewing…` or `finalizing…`. The steps of
Automatic Review, such as `returning for Rework` and `accepting`, are there too. It comes before
the bar and the other lines, so it stays visible when the bottom of a card is cut off. What is
done, such as `checks passed` and `agent approved`, stays at the end, because the bar already
shows it. While an item waits in the Merge Queue, the card leaves out that its agent is `idle`;
while its checks wait, it leaves out that its agent is `queued`. In a narrow column
`merge queue · 2 ahead` becomes `merge · 2 ahead` and then `merge +2`, and
`check queue · 2 ahead` becomes `check · 2 ahead` and then `check +2`; in Chinese
`排队合并 · 前面 2 项`, `合并 · 前面 2 项`, `合并 +2` and `排队校验 · 前面 2 项`,
`校验 · 前面 2 项`, `校验 +2`. No form cuts the number.

The bar says how far an item has come, and the number after it how many parts of how many are
done. The part that is done has the colour of the priority. It is full only once everything is
done. While somebody is at work, [a light](#the-light-on-a-progress-bar) moves over it.

- In Progress, it has the
  [steps that the agent reports](working-with-agents.md#how-far-an-agent-is). An empty bar without
  a number means that the agent has not reported any steps yet. For an item at another machine,
  they [come from there](machines.md#while-an-agent-works-on-another-machine).
- In Review, it has the stages up to Done, and only those that this board has: the
  [checks](review-and-merge.md#item-check), if the Definition of Done has an entry with a `check`;
  the review, if [Automatic Review](review-and-merge.md#automatic-review) is on or you have
  started one; and your acceptance with the merge. The last one is done only in Done, so an item
  in Review has at most `2/3`.

In Review, a stage counts once it has passed, for the commit that the item is at. After a new
commit the checks and the review are open again from the next refresh on, and after a
[Rework](review-and-merge.md#rework) everything begins anew. A stage that has failed is not done,
and the lines below the bar say what went wrong. The details name the stage that comes next:
`stage: 1/3 · next: review`. `item show` has the same line, and `stages` with `--json`. The [board
of another machine](machines.md#open-a-board-on-another-machine) does not know the settings and the
commits there: it counts a review only once there is one, checks only once they have run, and new
commits not at all.

An item in Review says how many lines it adds, in green, and removes, in red, after a grey
`diff:`. It is about what [`D`](review-and-merge.md#looking-at-the-changes) shows by default: the
commits on the item's own branch, without what is not committed and without what others have done
on the Base Branch. No lines are counted of binary files. A new commit counts from the next
refresh on. An item without a branch of its own does not have this line, nor does any on the
[board of another machine](machines.md#open-a-board-on-another-machine). The details add the
number of files: `changes: +131 -36 in 7 files`.

The due date only has a year if that is not the current one. Once it is over it is yellow,
as in `due 12-24 · overdue`.

The time, such as `12m`, `3h` or `2d`, is on the cards in In Progress, Blocked and Review.
It says for how long the current step has gone on, so that an agent that may be stuck and
an item that has waited for a day stand out. It counts from the last change of the status,
or from the start of the checks, the review or the merge while one of them is under way. For
an item that [waits to be merged](review-and-merge.md#one-merge-at-a-time) it counts from
when it was accepted.
While an agent waits for you, it says for how long. It goes on by itself.

A card in Done shows how long the item took in all, such as `5pt·P1·1h8m`: from its first
time In Progress until it was completed, the same cycle time as `report cycle`. It has two
units, the larger one and the next (`1h8m`, `2d3h`), or `45m` under an hour and `<1m` under
a minute. It never changes and does not count as waiting for anything. An item that was
never In Progress has none, and neither does one in Cancelled or Archived. A card of the
[board of another machine](machines.md#open-a-board-on-another-machine) shows it as well.

#### What a narrow column shortens

A narrow column shortens the first line, to `5·P1·12m`. If that does not fit either, the
time is left out, and then the points. A Done card tries those forms with its two-unit time
first, then with the one-unit time, such as `5·P1·1h`, and only then leaves the time out
and shortens the points in the same order. If the priority does not fit next to the difficulty
mark, the difficulty mark gives way to it first; if the priority has no room without the
mark either, the mark stays. The key is never cut, and `✓`, `⛓` and `◎` keep their order. Where
not even the first of them has room behind the key, it goes into the free cell before it, as in
`✓S-372`, or `▸✓S-372` on the selected card. So you always see which cards are marked. What else
there is stays behind the key if it fits; otherwise `…` stands for it, or nothing if the column has
no room for that either. The difficulty never goes before the key.

`diff: +1310 -366` becomes `diff: +1310-366`, then
`+1310 -366` without the label, `+1310-366` and at last `+1k-366`. Where a bar would have fewer
than four cells, only its number is left. A kind that does not fit into one line is left out. In
its title a narrow column shortens the status and keeps the number of items: `In Pr… (12)`. Where
the beginning that is left could also be that of another column, the title has a short name instead,
so Ready and Review are `Rdy (5)` and `Rev (4)` and never both `Re…`. The blank before the number
can be left out for it: `Rdy(12)`.

### Cards in an expanded column

The cards of the expanded column show more, in at most three lines beyond what every card
shows. A card in a neighbour column looks as it does when no column is expanded. The title is
never cut, and what a narrow column shortens or leaves out is written in full.

| Column | What a card shows in addition |
|---|---|
| Backlog, Ready, Cancelled, Archived | the beginning of the description, the labels, the unfinished items it waits for |
| In Progress | the first line of the reason it was returned, such as `rework: Tests are missing.`, the step that is being done, such as `step 3 of 5` after the agent reported `2/5`, and how many acceptance criteria are met, such as `acceptance: 2/3` |
| Blocked | the first line of the reason it was returned, such as `rework: Tests are missing.`, then why it is blocked, in at most two lines more |
| Review | the beginning of the Completion Report and of the Reviewer's note |
| Done | the beginning of the Completion Report and when it was completed |

A row without anything to say takes no room, and nothing that the card already says is
repeated. A returned item adds the first line of its latest reason, in Chinese `退回：…`. The
description, the Completion Report and the Reviewer's note are Markdown: the card shows the
first paragraph that has something in it, without the marks of headings, lists and code, on one
line that ends in `…` when it does not fit. A blocked reason wraps onto at most three lines
(one fewer when the reason of a return is there) and ends in `…` when it is longer. The details
have all of it.

### Cancelled and archived items

Cancelled items are hidden by default so the board keeps its six-column
layout. Press `C` to append a dimmed Cancelled column; press it again to hide
the column. `Cancelled → Backlog` remains a legal move (`m`) to reopen an item.
While a sprint is active, the Current work has only what was cancelled in that
sprint; `V` → **All items** shows the rest.

Archived items work the same way: press `H` to append a dimmed Archived column
(newest archive first). Archived cards are frozen — workflow actions ask you to
restore them first — and `A` on a marked archived card unarchives it.

## Your turn

While items wait for you, the header starts with their number, such as
`⚠ your turn: 3 (y)`. It counts the whole board, also what is off the screen, hidden by
the filter or not in the sprint you are viewing. `y` selects the next of them, in the
order of the columns, and goes back to the first after the last. If the filter hides
that item, the filter is cleared; if the view lacks one, the board goes back to *Current
work*. An item counts while

- it waits for you to accept it, or its review or merge ended without that,
- its agent ran `item block`, or stopped without a report,
- Automatic Review or Automatic Acceptance stopped and left it to you,
- its [queued start](working-with-agents.md#items-that-start-by-themselves) failed,
- [another machine](machines.md#what-another-machine-has-finished) has finished it, but its commits
  cannot be taken in here, or
- its agent, Reviewer or Finalizer is Waiting for Approval, from the first moment.

These are the rules for [notifications](facilitator-and-notifications.md#notifications),
but the number needs no setting, and an item counts until you have dealt with it,
however long that takes. What somebody is at work on does not count, and neither does an
item that waits to be merged or started, or that you blocked or moved to Review yourself. If
you cancel a review or a merge, the item waits for you as before.

## All boards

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
come first, and `•` marks the one you are on. Enter changes to the selected board, Esc or `q`
stays. When something waits for you on another board, the header says how many items do,
such as `other boards: 2 (o)`. A board that you [share](machines.md#share-a-board) has
`shared` behind its numbers, or `copy failed`. One that you have
[joined](machines.md#open-a-board-on-another-machine) has `on mac, as of 14:02`.

- The change happens in the same pane, and settings under `[boards.<slug>]` apply to the
  board you are on. The shortcut in the repository of the new board now brings this pane,
  and in that of the old one it opens another. If two panes show the same board, it takes
  the one in your tab, if there is one.
- Each board keeps its filter, marks, selection and drafts until you quit. An open form keeps
  what you typed after the board ends too: the next time the form opens, it goes on from there,
  until you submit or discard it. So do the [notes of a Retrospective](sprints.md#retrospective).
- A start, merge or message that is under way goes on. The status line says so, such as
  `api: starting S-1`, and then `api: a result waits`. You read the result on the board
  that it belongs to, once you are back there. If you quit before it is done, that is the
  same as quitting on that board.
- Only the board on the screen looks after its agents. The others are like closed boards:
  what their agents do arrives through the plugin's event hook, and Automatic Review goes
  on there with the [background timer](facilitator-and-notifications.md#background-timer).
- If somebody [deletes](commands.md#delete-a-board) the board that is open, the window says
  so within a moment. It shows nothing of the board any more, changes nothing and leaves its
  agents alone. `o` or Enter lists the other boards, `q` or Esc quits. Text in an open form
  is gone as well. The shortcut no longer brings this window: in the same repository it
  opens another one, for the next board there. Once you go on with another board in the old
  window, the shortcut in the repository of that board finds it as usual.

## Keys

`q` and `Esc` do the same wherever you are not typing: each press steps back one layer, and
only the outermost layer quits the board. On the board the layers are, in this order, the
marks, the filter, an expanded column, and a closed sprint chosen from the sprint history
(back to **Current work**); with none of these, `q` quits. Where you type — a form, the
filter, the planner, the feedback of the Sprint Review or a list with a search box — `q` is
the letter q and `Esc` closes, asking first when there is text that has not been saved. In an
overlay without a text input, `q` or `Esc` closes it; in a selector it cancels, and in a
confirmation it answers no and never yes. `[keys] quit` moves all of this to another key, and
`Ctrl-C` quits at once from anywhere. The footer names what the quit key will do next.

The footer shows the keys that help with the selected item, as `[keys]` binds
them: `D`, `w`, `v` and `d` in Review, `D`, `f` and `p` once an agent works on it,
`s` in Ready, and `y` while [items wait for you](#your-turn). Where the board has only one
column, the hint to expand it is left out, because it cannot be expanded. In a narrow window the
most useful ones stay, and `⋯ More` [leads to all of them](#more-hints-than-fit) in place of `q Quit`. `?` explains the [marks on the
cards](#cards) and lists all keys as `[keys]` binds them, in two columns from 116 columns on;
`no key` stands for an action that has [left its key to another one](configuration.md#keys), or
is bound to something no key sends, such as a tab, and the name to set under `[keys]` is behind
it. Messages that tell what to do with an item whose agent is Waiting for Approval name the
keys bound in `[keys]` as well, also in the details and the history, and name an action
without a key as `no key`. While you type a filter, or a form or another overlay is open, the footer shows the keys for
that instead, and the one that ends or closes it is always there. The line above the columns
shows what an action came to, or why a key did nothing, until you press the next key. What a
background start or merge reports while a form or another overlay is open appears once that is
closed.

TUI item actions mirror the CLI:

| CLI | TUI |
|---|---|
| `item new` | `n` |
| `item edit` | `e` (a click can also [edit it on the board](#edit-an-item-on-the-board)) |
| `item edit --machine` / `--clear-machine` | `M` (also for all marked items; choose a machine, type the name of a new one unless there is a [hub](machines.md#assign-items), or cancel the assignment) |
| `item take-back` | `M` on an item that is [at another machine](machines.md#take-an-item-back); asks first |
| `hub away` / `hub back` | `Ctrl-O` in the list of `M`, on the [machine that leaves](machines.md#take-a-machine-with-you) or is back; asks first |
| `hub machine` | `Ctrl-E` in the list of `M`, on the machine whose [alias or colour](machines.md#set-an-alias-or-a-colour) you want to change |
| `item move` | `m` (only legal transitions are listed) |
| `item move --to` (batch) | Space marks items, then `m` moves them together |
| `item archive` (batch) | `A` archives all marked items |
| `item unarchive` | `H` shows the Archived column, `A` restores marked archived items |
| `item depend` / `item undepend` | `a` (list of items; type to filter, `Space` adds or removes) |
| — | `P` (into the active sprint or back to the backlog, also for all marked items) |
| `item rank` | `[` / `]` (within the same priority group; [only in Backlog, and in Ready for what is not queued](#columns)) |
| undo the last move | `Ctrl-Z` (single-item moves) |
| `item start` | `s` (agent kind dropdown + dry-run toggle; dry-run shows the prompt) |
| `item start` (several keys) | Space marks items, then `s` starts them together |
| `item start --on NAME` | `M` to assign it, then `s` |
| `item start --queue` | `s` as well: the dialog says [what starts now and what waits](working-with-agents.md#items-that-start-by-themselves) |
| `item start --queue --anywhere` | — (`s` lets [the queue choose](machines.md#let-the-queue-choose-the-machine) only if the settings say so) |
| `item unqueue` | `s` while the item is queued or its agent is being started, then `c` |
| `item review start` | `v` on a Review item (same agent/dry-run form); Automatic Review starts it too |
| `item review cancel` | `v` while the review goes on, then `c` |
| — | `D` (the item's changes; see [Looking at the changes](review-and-merge.md#looking-at-the-changes)) |
| `item check` | — (agents run it before they report; Automatic Review and accepting with `d` run what has not passed yet) |
| `item rework` | `w` on a Review item (form with the Reviewer's opinion, the failed checks or the merge failure) |
| Review → Done | `d` (confirmation; merge/cleanup runs when `[finalize]` is set) |
| `item finalize cancel` | `d` while the merge goes on or the item waits for it, then `c` |
| `push` | `>` ([asks first](review-and-merge.md#push-from-the-board)) |
| `item prompt` | `p` (send a message to the linked agent) |
| `item focus` | `f` (jump to the agent working on the item, or to its tab, workspace or worktree) |
| `item link` | `L` |
| `item unlink` | `U` (confirmation) |
| `item block` / `item unblock` | `b` / `u` (reason/note prompt) |
| `item show` | Enter (read-only overlay; `e` edits the item) |
| — | `i` (shows or hides the Details panel under the columns) |
| `item list` | Board + `/` filter |
| `item list --status cancelled` | `C` toggles the Cancelled column |
| `item list --include-archived` | `H` toggles the Archived column |
| `standup` | `t` (scrollable overlay; `r` refresh, `w` write Markdown) |
| `sprint review` | `I` (`a` add feedback, `w` write the document) |
| `follow-up list` | `O` (`a` shows all or only the open ones) |
| `follow-up file` / `follow-up dismiss` | `O`, then `n` / `x` |
| `retro write` | `T` (`d` draft with the planner, `e` edit the notes, `w` write the document, `x` discard the notes) |
| `report burndown` | `B` (chart for the active sprint, or the last closed one) |
| `report cfd` | `F` (cumulative flow for the active sprint, or the last closed one) |
| `report flow` | `Q` (stage summary for the active sprint, or the last closed one) |
| — | `W` (swimlanes grouped by kind/label/agent/machine; `g` cycles the grouping) |
| — | `,` (opens the [config file](configuration.md#the-file) of this computer in [your editor](#your-editor)) |
| — | `z` (expands the current column, or restores all columns; see [Columns](#columns)) |

Both have the same rules for a move, a start, a Rework and an acceptance. If one of them
is in the way, the TUI says what you can do about it on the board. There is no `--force`
in the TUI; use the CLI for that.

Moving through the `m` picker keeps the blocking semantics: choosing Blocked
opens the same reason prompt as `b` and records `blocked_by=human`; moving a
blocked item back to In Progress opens the same note prompt as `u`.

### Several items at once

In the TUI, `Space` marks or unmarks the selected card (`✓`); the header shows how many
are marked, and the footer the keys for them. `m` with marks opens a batch move picker
that only offers transitions legal for **every** marked item; blocking is excluded there
(use `b` for a single item with a reason). `s` starts an agent on every marked item, each on
the [machine](machines.md#start-an-item-on-another-machine) that it is assigned to, while
`m` to In Progress only changes the status. `A` archives all marked items and releases
their managed tabs/badges; on an archived card it restores instead. If one item of the
batch cannot be archived, for example because it has been dispatched to another machine,
the others are still archived and the board refreshes; its mark stays. When one item stayed,
the status line says which and why, such as `S-2 dispatched to mini`; when several stayed, it
lists only their keys, such as `failed: S-2, S-4`, before the count and any hint that a tab
stays open in another Herdr session, so they fit an 80-column window. If clearing the link of
an archived item fails, the status line says so as well. Pressing `A` again leaves the items
that were just archived where they are. Archiving a card that
already entered the flow (Ready, In Progress, Blocked or Review) asks for confirmation,
because it removes the item from sprint accounting. `P` moves all marked items into the
active sprint, or back to the backlog if they are all in it already. Items that are Done,
Cancelled, archived or already in the sprint are skipped; the message says how many were
moved, and how many were skipped and why. As with `A`, items that already entered the flow
only leave the sprint after a confirmation. When you confirm, the marked items are looked at
again: items that were archived, became Done or Cancelled, or left the sprint meanwhile are
skipped and named in the message; the rest return to the backlog. `M` assigns all marked items to a
[machine](commands.md#machines), or none if one of them cannot be. `Esc` and `q` clear the marks
first, then the filter, then an expanded column, then leave a closed sprint view, one at a
time, and only quit when there is none of these.

### Mouse, undo and refresh

Mouse capture is enabled by default. Set `[ui] mouse = false` to restore terminal text
selection.

A left click selects what is under the pointer, and a double click expands the column there,
see [Columns](#columns), or does what the key for it does in an overlay. `Enter` opens the
details of the selected card; in the column that was expanded before the first click, so does
a double click on a card, while one on the title, frame or blank part restores all columns:

| Place | Click | Double click |
|---|---|---|
| A card | selects it; if another column is expanded, expands this one instead | expands the column; if it was this column that was expanded before the first click, opens the details of the card |
| The title of a column, its frame, or where it has no card | goes to the column, to the card you had selected there; the rest as on a card | expands the column; if it was this column that was expanded before the first click, restores all columns |
| `‹` or `›` beside the columns, at any height | goes to the nearest column that is [hidden on that side](#columns-in-a-narrow-window); if another column is expanded, expands this one instead | goes on to the one behind it as well |
| A list in an overlay | selects the entry | moves the item, [which may ask first](#hints-in-the-last-line), assigns it to the machine, switches to the board, shows the sprint or takes the option |
| The list of dependencies | selects the item | adds or removes it, like `Space` |
| The list of follow-ups | selects the follow-up | nothing more |
| An action in the Retrospective that is not a work item yet | selects the action | marks it for the Product Backlog or takes the mark away, like `Space` |
| `[ Discard notes ]` on the lower side of the Retrospective | [asks whether to discard them](sprints.md#retrospective) | the same |
| A field of a form | goes to it; one for several lines also opens the [text box](#the-text-box) | opens its options, or changes a switch; nothing more where you type right into the field |
| The message to an agent or to the planner, or the reason or note when you block or unblock an item; or `[ Edit text ]` below it | opens the [text box](#the-text-box) | nothing more |
| The text in the text box | puts the cursor there; below the text, at its end | the same |
| `[ Done ]`, `[ Open in editor ]` or `[ Discard ]` below it | [does that](#the-text-box) | the same |
| A button of a form | goes to it | submits the form, or cancels it |
| A hint in the last line, such as `s Start` or `Esc Close` | is that key, [with a few exceptions](#hints-in-the-last-line) | the same: two quick clicks are not two keys |
| `⋯ More` in the last line | opens the [list of all that you can do](#more-hints-than-fit) now | the same |
| A line in that list, such as `d  Accept` | is that hint | the same |
| A button below a question, such as `[ Accept ]` or `[ No ]` | answers it | the same |
| `[ Alias and colour ]` and `[ Close ]` below the list of the machines | [opens the form](machines.md#set-an-alias-or-a-colour) for the selected machine, or closes the list | the same |
| `not pushed`, `pushing…` or `push failed` in the header, in any of its rows at the right end | opens the [question whether to push](review-and-merge.md#push-from-the-board) | nothing more |
| A button of that question | goes to it; if it is the chosen one already, does what it says | does what it says |
| `[▲▲]`, `[ ▲ ]`, `[ ▼ ]` or `[▼▼]` in its upper border | [turns the pages](review-and-merge.md#push-from-the-board) | turns two of them |
| The right side of its frame, if it shows a long reason of a failure | [goes to that place](review-and-merge.md#push-from-the-board) in the text | goes on from there |

Clicks anywhere else change nothing: outside an overlay, on the text of a question, a chart or a
text. Nor do those on the actions of the Retrospective while it asks about a document that exists
already or about discarding your notes. So a stray click never loses what you have entered. For the
second click of a double click you have 0.4 seconds, and it belongs to what the first one
selected, even if that has moved away from under the pointer. In a column it may be up to three
cells to the side and two lines up or down, also on the next card, so that two taps with a
finger are enough; the first click decides whether it hit a card and which one; in an overlay
it has to be right next to the first one, on the same entry or field. A third click is a new
one, and so is one after you have turned the wheel or pressed a key. If a click has opened a
[question](#hints-in-the-last-line), the next one answers it only after 0.4 seconds, wherever it
is: nobody reads that fast. While you type a filter,
clicks and double clicks still do what the table above says; only a double click on a card of
the expanded column, which opens its details, and a click on `⏎/Esc End input` end the input and
keep the filter.

The wheel or a trackpad scrolls what is under the pointer:

- **A column**: the selection goes to it, to the card you had selected there, and up or down
  from there. It stops at the ends of the column and never goes on to another one. Over the
  header, the footer and `‹` or `›`, the wheel moves the selection in the current column; over an
  empty column it does nothing.
- **The Details panel**: its text scrolls, and the selection stays.
- **An overlay**, wherever the pointer is: a text scrolls by one line for each event, and in
  a list the selected row moves and stops at the ends. A form's reason for not submitting
  scrolls when it is taller than its rows; otherwise the fields of a form scroll when the
  form is too low for all of them, and the field with the keys stays in sight; in the text box
  the text scrolls, and its cursor stays in sight; questions, charts and forms that fit take no
  notice. The wheel never changes what you have entered.

One notch of a wheel moves the selection by about one card, and it stops when your hand
does. A scroll belongs to the place where it began, until the wheel has been still for 0.3
seconds: if the pointer gets over another column or an overlay opens meanwhile, the rest does
nothing there. Scrolling sideways has no effect. The wheel also works while you type a
filter, and unlike a key it leaves the message above the columns on the screen.

#### Hints in the last line

The last line shows the keys that work right now, on the board and in every overlay. A click or
tap on a hint is the same as the key, also if you have [chosen another one](configuration.md#keys)
for it. So the board can be used without a keyboard, for example on a tablet. `M Machines` is there
with a [hub](machines.md) or once an item is assigned to a machine. The blanks on both sides of a
hint belong to it, the `•` between two hints does not. Where a key would open your editor for a text
of several lines, a click opens the [text box](#the-text-box) instead: `⏎ Edit text` in a form,
`e Edit` in the Retrospective, and `w Write` there as long as nobody has edited the draft of the
planner. Two kinds of hints are only there to read:

- those for several keys, such as `hjkl Navigate` or `←/→ Change`;
- `Quit`, because without a keyboard nothing brings you back to the board. What `Esc` and `q` do
  before that can be clicked: clear the marks or the filter, restore the columns, go back to the
  current work.

The last hint of an overlay closes it. If you have entered something there, the first click only
asks whether to [discard it](#esc-in-a-form), and the next one has to come after a moment.

What a key does at once and `Ctrl-Z` cannot take back, **a click asks about first**, with buttons for
the answer. So does one that opens [your editor](#your-editor). The keyboard asks no more than it
always did. These clicks ask:

- **on the board, for marked items**: archive, restore, to the sprint and to the backlog;
- **in the list of the columns**: accept an item as Done, move several items at once, and move one
  item if undoing would not bring back everything: an agent is linked to it or it is at another
  machine, it has a review, checks or a merge, something waits in the start queue, or it goes to
  Review where an Automatic Review begins;
- **on the button of a form**: start agents or queue items, create an item, link, rework, a message
  to an agent, block, unblock, rename the board, start, plan or change a sprint, and how a machine
  looks;
- **in the list of the machines**: assign items, and say that a machine is back;
- **in the other overlays**: add or remove a dependency, make an item of a follow-up or dismiss it,
  write a document of the standup, the Sprint Review or the Retrospective, add feedback, have the
  planner draft the notes, send a message to the planner, have it write the plan, and clear the
  chat with it;
- **wherever your editor opens**: edit an item, or `[ Open in editor ]` in the [text
  box](#the-text-box). The question names the editor. Without a keyboard, do not go there: you could
  not save in it or leave it, and the board would not come back. For an item, the question has
  `[ Edit on the board ]` [instead](#edit-an-item-on-the-board); in the text box, answer no.

All other keys only show something, open a form, or ask by themselves, such as `d` to accept an item,
`X` to close the sprint or `x` to discard the notes of a Retrospective. A double click in the list of
the columns asks what the hint there asks. In the other lists and on the button of a form it asks
nothing, because two clicks are not a slip.

#### More hints than fit

Few windows have room for every hint: for an item in Review, they take almost 200 columns. If the last
line of the board leaves out any that you can click, it has `⋯ More` before `? Help`. No key does the
same. `q Quit` gives way to it, and if that is not enough, so do `? Help` and `M Machines`. What leads
back, such as `q Clear marks`, stays. All this fits from 34 columns on.

A click or tap on it opens the list of all that you can do now, whether the last line shows it or not:
one line for each hint, with its key, in the usual order. Only what no click does is missing, such as
`hjkl Navigate`, and the hint that leads back, which you have in the last line. The frame names the
selected item, or says how many are marked. A tap on a line is a tap on its hint: what
[asks first](#hints-in-the-last-line) still does, and on a [board of another
machine](machines.md#which-machines-may-change-a-board) there is only what that one allows. With a
keyboard, `↑` and `↓` go through the list, `Enter` takes the selected line, every key in the list works
right there, and `Esc` or `q` closes it.

If the window is too low as well, ` ↓ 5 ` on the lower side of the frame says how many lines are below,
and ` ↑ 3 ` on the upper side how many are above. A tap on that side turns the page; the wheel, a swipe,
`PgUp` and `PgDn` scroll as well.

The list goes along with the item, for example when the board goes on to it in Review. If another item
is selected by then, because yours has gone to another column or somebody has archived it, or if other
items are marked or something else has opened, the list closes and the line above the columns says why.
So you never do anything to an item that you have not chosen.

An overlay has `⋯ More` too, before the hint that closes it, if the last line leaves out something that
you cannot reach in another way: in the planner, the Sprint Review, the Retrospective, the follow-ups,
the standup and the details of an item, for example `d Draft` in the Retrospective in 34 columns.
Questions have a button for each answer instead, a click goes to a field of a form, and a double click
does what `Enter` does in a list.

#### Undo and refresh

`Ctrl-Z` undoes the last single-item move while its state has not changed (batch moves are
not undone); the item's history records that as a `move_undone` event. The board also asks
SQLite whether another process (for example the CLI) has written, and then reloads
within about 250 ms. What is written while it reloads is shown right after that.
`[ui] refresh_secs` still controls the periodic agent-state poll (1–300s).

### Filter

`/` filters by key, title, description, acceptance, external ref, agent, machine or label; a
machine is found by its name and by its alias;
Enter or `Esc` ends the input and keeps the filter. After that, `Esc`, `q` or `c` clears it, and
the selected item stays selected.

If the text is the key of an item in the view, that item is selected, whichever column it is
in and whatever else matches. So `/`, `S-11`, Enter and Enter again open the details of S-11,
also if other items mention it. Upper and lower case are the same, and so are blanks around
the key.

With any other text, the selected item stays selected as long as it matches. Otherwise the
first match in its column is selected, or if there is none, the first match in the leftmost
column that has one. A key that you only type on the way to a longer text, such as `S-1` in
`S-12`, makes no difference to what the longer text selects.

If no item in the view matches, none is selected, and the board says so, with the key that
clears the filter. When you clear it, the item you had selected before you typed the filter
is selected again.

## Details

The board opens without the Details panel, so that the columns have the whole
height. `i` shows the panel for the selected item under the columns and hides it
again. With `[ui] details = true` the board opens with it. The key only affects the
board that is open, never the config file. If the window is too low for the panel to
show a row of text beside the columns, it takes no rows and the columns keep them; the
line under the header then says `Enter opens details (window too low)`, and Enter opens
the same information in the popup.

The Details panel (`i`) shows the last ten events and any event notes (block reasons,
unblock notes, escalations), with times in your local time zone. `J` / `K` (or PageDown / PageUp) and
Home / End scroll it when the content is taller than the panel; they do nothing while it
is hidden, and it always appears from the top. Press Enter on a card to open a read-only
popup with the same information as the panel, laid out in sections: every field of the panel
is there, also when the panel is hidden, with timestamps, the full event history and wrapped
description/acceptance text; `j`/`k`, PageUp/PageDown and Home/End scroll it, `r` reloads
the snapshot in place (keeping the scroll position), `e` closes it and edits the item, and Esc, `q`
or Enter closes it. Background
refreshes leave the popup untouched so the text does not shift while it is being read,
except that an async review or finalize round changing state refreshes it once in place
(scroll position kept). The panel and the popup keep the line breaks and the indentation
of the description, the Completion Report and the notes of the Reviewer and the Finalizer,
and align long lines when they wrap. So do the standup, the Sprint Review, the
Retrospective and the planner.

While an item has been returned for [Rework](review-and-merge.md#rework) since it was last
accepted, the panel and the popup show it right after the title, before the description: the
kind when the record has one, who returned it (the kind of the Reviewer agent, `automatic
checks`, the `Finalizer` or `you`), the local time, which time it was, and then the whole reason
of the latest return, with its line breaks. Earlier returns stay in the history. It is still
there when the item is in Review again, and it is gone once the item is Done. A record from
before kinds were kept says who returned it without claiming a kind.

For a Done item that went through In Progress, the panel and the popup add a `cycle time`
line: the total, then the start and end in local time, such as
`cycle time: 1h8m · 2026-12-30 09:12 → 2026-12-30 10:20`. Cancelled and archived items have
none, nor does an item that was never In Progress.

## Forms

The TUI `n` key opens a full new-item form: Title, Kind, Priority, Sprint,
Points, Difficulty, Labels, Description, Acceptance and a Create button. Tab / Shift-Tab
moves between fields. When the window is too low for all fields, the form scrolls: the
field with the keys is always on the screen, the wheel or a touch scroll scrolls the
others, and the buttons stay in sight at the bottom. Every form of the board works like
this, such as the one that starts an agent and the one that edits a sprint.

When a form cannot be submitted, it says why inside the form itself, in the error colour,
right above its button or at the bottom when it has no button, so the reason is seen in a
window of only a few rows as well, where the status line is covered. A field that has to
change takes the keys and is scrolled into sight. A long reason wraps; when it is taller
than fits, the wheel, a touch scroll or PgUp/PgDn scrolls it. The reason goes once what was
entered changes or the form is submitted again. The status line above the columns still
says the same.

Kind / Priority / Sprint / Difficulty are dropdowns: Enter or Space opens the list, ↑/↓
selects and Enter confirms (←/→ also cycles quickly). On Description and Acceptance, which can
have several lines, you can type right away, Enter opens `$EDITOR` and a click opens the [text
box](#the-text-box); the form shows a preview. Enter on Create submits and Esc cancels; `q` is a letter in every field of a form,
whichever has the focus, and never cancels. New items follow the Sprint
field: `auto` joins the active sprint, `current` requires one, and `backlog`
keeps the item unassigned. The [difficulty](commands.md#difficulty) can stay `not set`. To
change or clear it later, edit the item with `e`, where it is a line of its own, or [on the
board](#edit-an-item-on-the-board).

On the board of another machine that [lets this computer change
it](machines.md#which-machines-may-change-a-board), a form stays open until that machine has
answered.

### The text box

A click or tap on the description or the acceptance criteria of an item that you create or [edit on
the board](#edit-an-item-on-the-board), or on the [reason of a
rework](review-and-merge.md#rework), opens a box over the form. In it you can write and change
several lines on the board itself, also without a keyboard of your own, for example on a tablet. The
hint `⏎ Edit text` below such a field opens it as well, and the hint `e Edit` in the
[Retrospective](sprints.md#retrospective) opens it for the notes. The keys `⏎` and `e` still open
[your editor](#your-editor).

A click or tap on the text opens it too where there is no other field: for a [message to an
agent](working-with-agents.md#send-a-message-to-an-agent), for the reason when you block an item and
the note when you unblock it, and for what you write to the [sprint
planner](sprints.md#sprint-planner). `[ Edit text ]` on the lower side of the frame does the same. The
keys do there what they always did: what you type goes to the end of the text, and `⏎` sends it, or
blocks or unblocks the item.

What you type goes in at the cursor, Enter begins a new line, and Backspace deletes the character
before the cursor. Tap the text to put the cursor there. The wheel or a finger scrolls a long text;
the cursor comes along, so that it is always on the screen. On a keyboard there are also the arrow
keys, `Home` and `End` for the row on the screen, `PgUp`, `PgDn` and `Delete`. A Chinese character or
an emoji is one character, however many it consists of.

Each of the buttons has a key too:

| Button | Key | |
|---|---|---|
| `[ Done ]` | `Ctrl-S` | puts the text into the form or the planner, or the notes into the Retrospective. You submit, send or write that as usual |
| `[ Open in editor ]` | `Ctrl-E` | goes on with the text in your editor, and from there back to the form; a click [asks first](#hints-in-the-last-line) |
| `[ Discard ]` | `Esc` | goes back to the form, which has the text from before; if you have changed it, this [asks first](#esc-in-a-form) |

While you write, the text is saved about once a second. If the board ends before you are done, even
without a warning, [it is there again](#what-goes-on-in-the-background) the next time you open the
form, the planner or the Retrospective.

### Edit an item on the board

With a click or tap on `e Edit`, you can change an item without your editor, for example on a tablet.
The question that it asks has a button for each way: `[ Edit on the board ]` (`b`) opens a form, and
`[ Open in editor ]` (`y`) your editor. The hint is in the last line of the board for items in Backlog
and Ready, or behind [`⋯ More`](#more-hints-than-fit) if the window has no room for it, and in the
details of every item that can be changed, which a [double click on its
card](#mouse-undo-and-refresh) opens. The key `e` opens [your
editor](#your-editor) as ever, without a question.

The form is the one for a new item, with what the item has now: its title, kind, priority, points,
difficulty, labels, description and acceptance criteria. Its external reference, due date, estimate,
time spent and machine are only in the editor, and saving leaves them as they are. `P` moves an item
into the sprint or out of it, and `M` assigns it to a machine.

`[ Save ]` does the same as [saving in the editor](#your-editor): only what you have changed is
written, and a field that somebody else has changed meanwhile is not replaced unseen. The form then
stays open and shows what the board has now. Save again to replace that with yours, or write it into
the field to keep it.

What you have written is kept until it is saved, also if the board ends. It is the same text that the
editor goes on with, so you can begin in one and finish in the other. `Esc` [asks
first](#esc-in-a-form) if you have changed something, and then discards all of it.

The form also works on the [board of another
machine](machines.md#which-machines-may-change-a-board) that lets this computer change it.

### Esc in a form

`Esc` closes a form right away only if you have not changed anything in it.
Otherwise the first `Esc` keeps the form and says
`Press again to discard what you entered`; a second one closes it, and any other key
goes on with the form. This holds for every form with a text input, the [text
box](#the-text-box), the feedback in the Sprint Review and the message in the sprint planner. A form that opens with values, such
as the length of a sprint or the name of the board, only asks if they differ from those.
While there is something to lose, the footer shows `Esc Esc Discard`.

### Pasted text

Pasted text goes into the current input as a whole: it never submits a form or
triggers a shortcut, and without an input nothing happens. Messages to an agent,
block reasons and notes, rework reasons, the description, the acceptance criteria
and the planner keep the line breaks. Inputs of one line, such as the title, the
labels and the filter, turn them into blanks, and number fields only take the
digits. In the [text box](#the-text-box) the text goes in at the cursor, otherwise at the end.

### Your editor

`item edit` without flags opens your editor on a simple template. The TUI `e` key does the
same with terminal suspend/resume. The template divides the description from the acceptance
criteria with `# Description` and `# Acceptance`. A line of either text that looks like such a
heading, in any capitalisation, is written with a `\` in front, and a line that starts with
`\` gets another one, as in Markdown; saved, the text is as it was.

Your editor is what `$VISUAL` names, or else `$EDITOR`. An empty variable counts as not set. If
neither is set, it is the first of `nvim`, `vim` and `vi` that is installed. A board that Herdr
has started often lacks the variables, and looks for these where your shell finds them. This
holds for everything that opens an editor.

What you write in the editor is not lost if it cannot be saved: a field is wrong, the
title is empty, the database refuses it or the editor exits with an error. The message
names the field and the file, which is in `unsaved/` in the state directory. Edit the
item again, with `item edit KEY` or `e`, and you go on from there, with the reason above
your text. So you do in the [form on the board](#edit-an-item-on-the-board). The full details of the item (`Enter`) show the reason and the file until
then. To discard the text, empty the file. Once it is saved, the file is removed. In the
forms of the board, your text stays in the form if the editor fails or does not open at all, and the
form says why. So do the planner and the Retrospective.

Only the fields of the item that you have changed are saved. What an agent or somebody else
changes in the others while your editor is open stays. If a field that you have changed has got
another value on the board in the meantime, nothing is saved: the message names these fields, and
your text is kept as above. Edit the item again to decide. What you save then replaces the value
on the board; to keep that one, write it into the field. On the board of another machine, `e`
[shows both texts first](machines.md#which-machines-may-change-a-board).

## What goes on in the background

Start, review, Rework and finalize runs and messages to an agent happen on background
workers. After you confirm, the card immediately shows `starting…`, `reviewing…`,
`returning…`, `finalizing…` or `messaging…`, before herdr has created the tab, booted
the agent or delivered the message; a second such action for the same item is rejected
while it runs. Quitting the board does not wait for them: a message that was being sent
may have arrived without being in the item's history. The planner is stopped, because nobody
would read its answer. A [push](review-and-merge.md#push-from-the-board) that you have confirmed is
done to its end, also without the board.

When its terminal is gone, the board quits by itself within seconds, in the same way: after
you close the window, SSH loses the connection or the pane disappears. A SIGTERM, for example
from `kill`, ends it the same way: it restores the terminal, tidies up as after `q`, and stops
what belongs to it. An open editor is told to end, and what it has written to the file of an
item is saved or [kept](#your-editor) as usual. An editor that goes on, for example in a
window of its own, keeps its file, and the next edit of the item goes on from there. The text
of a form that is open in the editor stays in `herdr-scrum-text-….md` in the directory for
temporary files. What you typed into a built-in form is kept in a draft under `unsaved/` and
is there again the next time that form opens; submitting the form or discarding it with `Esc`
removes the draft. Quitting with `q` or `Ctrl-C` keeps the draft, also when a restored draft is
left unchanged; if the form is back at the values it would have without a draft, its old draft
is removed.

When the board is stopped with a SIGTSTP, such as `kill -TSTP PID`, it gives
the terminal back before it stops: the shell gets a normal terminal with the first screen, not
the board's alternate screen. With `fg`, or a SIGCONT, it takes the terminal again in raw mode
and draws the board again, also when the window has changed its size in between. If the SIGCONT
comes before the board has stopped, it goes on without stopping.

A SIGSTOP, such as `kill -STOP PID`, cannot be caught, so the board cannot give the terminal
back before it stops, and the shell may take it meanwhile. When the board goes on after a
SIGCONT, it takes the terminal again in raw mode and draws once more, as after a SIGTSTP.

In a pane of its own there is no shell that could bring the board back, and the system stops no
process there. The board gives the terminal back all the same and waits for the SIGCONT, although
`ps` does not show it as stopped, and it ends when the pane is closed. An editor that you stop with
`Ctrl-Z` stops together with the board if you have started that from a shell; in a pane of its own,
neither stops.
