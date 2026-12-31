# A wait in Review changes the column of an item, not its status

On 2026-12-31 the human decided that an item goes to Blocked for as long as one of its agents is **Waiting for Approval**, also from Review, and is back where it was once the agent has its answer. An item in progress did so before. In Review the **Developer Agent**, the **Reviewer** and the **Finalizer** waited in a column that looks as if all were well, and only the count of **Your Turn** gave them away.

The item keeps the status Review meanwhile. `Item::column` in `domain` says which column it belongs in now: Blocked if one of its agents waits in Review, and its status otherwise. These rules belong to it:

- **What a human sees goes by the column, what may happen goes by the status.** The board, `item list --status`, `item show`, `--json`, the standup, the counts and the limits use `column`. Guards, moves, Automatic Review, the **Merge Queue** and backups use `status`. A new place that shows, lists or counts items by status has to use `column`.
- **A wait changes nothing else.** The checks, the verdict, the acceptance and the place in the Merge Queue stay as they are, and what an agent brings to an end while the item is in Blocked counts as always. A merge that waits still gives up its place, as [ADR 0003](0003-an-approval-can-accept-and-merge.md) says.
- **Only the agent ends its wait.** It goes on, stops, exits or hands in its result. `item unblock` refuses and names the way to the agent, because nothing that the human says to the board answers the question.
- **What somebody declares stays a status.** `item block` on an item in Review ends its visit there, as before, and lasts until it is taken back, whatever the agents do.
- **In Progress stays as it was.** There the status changes to Blocked and back. That visit has no records that a change of the status would end.

Each wait is recorded where it belongs: that of a Reviewer or Finalizer in its round, and that of a Developer Agent with the item, also if it works at another **Machine**. With several of them at once, the item names the one that has waited for the longest. The history has an event for the beginning, of which the human is notified once, and one for the end.

## Considered Options

- **Change the status to Blocked and record where the item came from**: rejected. When an item leaves Review, its checks, review, acceptance and merge end on purpose, because the work may change afterwards. All of these rules would need an exception for a Blocked that is none. So would everything that only accepts an item in Review: a verdict, the end of a merge, a report, the next step of Automatic Review and the turn in the Merge Queue. Whoever forgot one would lose a finished review because somebody was asked for a permission. The way back would have to restore what only a wait may restore, also after a crash in between.
- **Leave the item in Review and only mark its card**: rejected. That is what the human could not see. Blocked is the column where they look for what waits for them.
- **Give the Reviewer or Finalizer a card of its own**: rejected. The board shows work, not agents, and the human would have to put the two together.
- **Compute the column of items in progress as well**, instead of changing their status: rejected for now. It would be one rule for both, but the sync, the **Escalations**, the reports and older versions at other Machines go by that status, and an item in progress loses nothing by the change.

## Consequences

- The time of a wait counts as Review in the stage times and in the cumulative flow, because the item has not left that stage. The impediment log has it as a blocked period, and the limit for Review does not count the item meanwhile.
- `--json` of a command says `"status": "blocked"` and `"blocked_by": "agent"`, as for an item in progress, and `waiting` names the agent. A script that waits for `review` waits for as long as the human does. A backup has the status itself, without the wait: it is about an agent that is there now.
- Another Machine has always said that its agent waits, whatever the status of the item. So this works with an older version there, and the protocol of the **Hub** stays as it is.
- What can be done with the item while it is in Blocked is what can be done in Review. The footer has the key to the agent first.
