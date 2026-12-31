# Automation runs between start and acceptance

> **Superseded in part by [ADR 0003](0003-an-approval-can-accept-and-merge.md)** (2026-12-27). A board can now accept what the Reviewer approves without a human. That replaces the second half of the rejected "Full autopilot" and the first consequence below, and acceptance is a human decision only where `review.auto_done` is off. Everything else still holds, above all that nothing starts the next Ready item. [ADR 0004](0004-queued-items-start-by-themselves.md) (also 2026-12-27) does not change that: it starts only items that a human has queued, once their dependencies are Done and there is room.

Once a human has started an item, the board may act on its own until a human accepts it. **Automatic Review** checks an item that reaches Review, has a **Reviewer** judge it, and returns it for **Rework** a limited number of times. Starting an item and accepting it into Done stay human decisions. This policy belongs to the review settings, not to the **Facilitator**, so [ADR 0001](0001-facilitator-never-decides.md) still holds: the Facilitator never changes an item's status.

## Considered Options

- **Every step by hand**: rejected. A rejected item waits until the human notices it and copies the Reviewer's notes to the agent, and neither step needs their judgement.
- **Full autopilot** (start the next Ready item, accept whatever the Reviewer approves): rejected. What to work on next and whether the result is good enough are the human's accountability, and a wrong call would reach the **Base Branch** before anyone looked.
- **Let the Facilitator run the cycle**: rejected. It would have to change an item's status, which ADR 0001 rules out.

## Consequences

- Automatic Review and `review.auto_done` cannot both take effect, because together they would carry an item from start to Done with no human in between. When both are set, Automatic Review does not run and `doctor` reports the conflict. `auto_done` keeps working for reviews a human starts.
- An agent that merely stops is not taken as finished, since it may be asking a question. Only an explicit move to Review, normally a **Completion Report**, starts Automatic Review.
- A step runs in the Herdr session of the item's agent. While that session exists, no other one takes a step for it, even if nothing syncs there. If it has ended, whichever session notices first goes on: with a step that nobody has begun at once, because that does no harm to an agent that is still alive. Its agents, among them a Reviewer or Finalizer, only count as gone after nobody could reach the session for about two minutes, because an update of Herdr also interrupts one for a moment. What follows is the same as when an agent exits. In particular, that is not a Completion Report and starts no Automatic Review. A process that may not see the sockets, as in a sandbox, takes no session for ended.
- A Reviewer that has ended its turn only until its own tests are through has not stopped, and Automatic Review goes on. It runs them with `item review test`, and the rules are those for the tests of a Finalizer in [ADR 0003](0003-an-approval-can-accept-and-merge.md). A Reviewer that runs a test in the background without that command, or that an older version has briefed, still counts as stopped.
- After the last automatic round the item stays in Review and the human is notified. A Rework the human asks for starts the count again.
