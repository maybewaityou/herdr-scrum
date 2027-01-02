# Reports

[← README](../README.md) · **English** | [简体中文](reports.zh-CN.md)

## Standup

`standup` reports yesterday (items that reached Review/Done in the window),
today (In Progress), and blockers. `--out` writes the Markdown report to a file.
`--since` takes a positive duration such as `24h`, `7d` or `90m`, or an RFC3339
timestamp in the past; negative and future values are refused with those examples.
An item that another [machine](machines.md) works on says which one, such as
`Blocked (on mini)`; in `--json` it is `machine`, which is `null` when the item is
worked on here. The same holds in the board's standup, also in Chinese; there a machine with an
[alias](machines.md#machine-aliases) is shown by its alias, while `standup` and `--json` keep the
real name.

In the TUI, `t` opens the same report as a scrollable overlay over the whole
board (not just the sprint currently in view). `↑`/`↓`, `j`/`k` and PageUp/
PageDown scroll; `r` rebuilds the snapshot from the latest board state and
`w` writes `standup-YYYY-MM-DD.md` next to the repository root (or in the
working directory when the board has no repo). Esc, `q` or `t` closes it.
The overlay's messages, such as the path `w` wrote or why the write failed, wrap
at the top of the report and scroll with it when they do not fit on the footer
line; a message that fits stays centered in the footer line as before.

## Burndown

`report snapshot` records today's remaining/done points for the active sprint. Snapshots
also happen automatically (best effort) on `sync`, TUI reloads and `sprint close`;
repeated writes on the same day update that day's row.

`report burndown` defaults to the active sprint (then the most recently closed one),
supports `--sprint NAME` and renders a Markdown table plus ASCII bars whose `|` marks
the ideal burndown position, or JSON with `--format json`. `--out` writes to a file.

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

## Cumulative flow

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
items than rows the heights are approximate. Esc or `q` closes it.

## Swimlanes

`W` opens a swimlane overlay in the TUI: rows are lanes and columns are the six
statuses, with each cell listing the item keys in that status. Keys that do not
fit are counted instead: `S-20 S-21 +3` stands for five items, and a narrow cell
shows only the number, such as `+5`. Done begins with what was completed last, as on
the board. Lanes are grouped by item [kind](commands.md#kind) by default; `g` cycles kind, label and
agent, and also [machine](commands.md#machines) while one of the items shown is assigned
to one. The items without a machine are in the last lane then. Grouping by label lists
an item in each of its label lanes. The overlay reads the items currently shown on the
board (respecting the view and filter), skips archived and cancelled items, and closes
with Esc or `q`. While a filter is set, the title names it, and an overlay without a
match says so.

## Velocity, lead time and cycle time

`report velocity` lists the most recent closed sprints with committed points
(sum at close, excluding Cancelled), done points (velocity), completion
percentage and the average. Sprints closed before this feature show `-` for
committed. `report cycle` lists Done items with lead time (`created_at` →
completion) and cycle time (first In Progress → completion), plus average and
median, as Markdown or JSON.

## Flow report

`report flow [--sprint NAME] [--format md|json] [--out FILE]` breaks a sprint's Done items
into stages, using only their history. Without `--sprint` it uses the active sprint, then the
most recently closed one. Cancelled items are not listed; archived Done items are.

For every Done item it shows the development from the first In Progress to the first Completion
Report, review and rework from there to the last approval, merge and queue from that approval
to Done, the total from the first In Progress to Done (the same cycle time as `report cycle`),
the number of Reworks, the Machine and the points. A stage an item did not go through is `-`
and does not count in the averages. Time an agent spends Waiting for Approval in Review counts
as review and rework, as in the stage times (ADR 0006): the stages follow the history as it is.

The summary gives the median, average and longest of each stage, with the item that was
longest. Another table has one row per Machine with its number of completed items and, for each
stage, the median, average and longest, with the longest item. The Markdown shows a Machine by
its [alias](machines.md#machine-aliases); on a joined board it uses the aliases that the copy
carries, as the board does. The JSON of each item and Machine keeps the real name in `machine`
and has `machine_alias` beside it (the alias is `null` when there is none), and each Machine
has the full median, average and longest of every stage.

Merge capacity is measured between consecutive merges of the sprint when the later item was
already waiting in the Merge Queue: the average gap between those merges, how many merges that
is per hour, and the average number of items In Progress during those gaps, weighted by the
actual overlap in seconds. Only an item whose Finalizer actually merged a branch counts as a
merge: one whose merge was cancelled and was then moved to Done, or whose Finalizer only
cleaned up without a branch, has no merge stage and is left out of the merge count and
capacity. It is `-` when no merge was measured that way.

In the TUI, `Q` opens the summary as a Flow window, placed and styled like the burndown and
cumulative flow windows. It shows the same stage summary, the statistics of each Machine and
the merge capacity; `↑`/`↓` and the wheel, a touchpad or a touch screen scroll when there is
more than fits, and Esc or `q` closes it.

## Aging and Impediments

- **WIP aging**: `report aging [--hours 48] [--stale]` lists In Progress, Blocked and
  Review items by how long they have sat in their status. `--hours` must be a whole number
  of at least 1; other values are refused. One whose agent [waits for you in
  Review](working-with-agents.md#when-an-agent-waits-for-you-in-review) is Blocked here, since
  the agent began to wait. That is a blocked period in the next report as well.
- **Impediments**: `report impediments [--sprint NAME]` pairs every block with its
  unblock: reason, who raised it (human/agent), duration and resolution. `standup` shows
  each open block's reason and age, and `retro write` adds an *Impediments* section for
  the sprint.
