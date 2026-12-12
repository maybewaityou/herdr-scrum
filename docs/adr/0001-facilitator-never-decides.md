# The Facilitator facilitates, it never decides

The **Facilitator** carries out Scrum Master facilitation on a **Board**: escalating **Impediments** and **Waiting for Approval**, the daily standup, and Sprint cadence reminders. Accountability stays with the human, who holds both the Product Owner and Scrum Master accountabilities. The Facilitator may read the board, notify the human, record its own events and send follow-up messages to **Developer Agents**. It never changes an item's status, order, points or Sprint scope, and it never messages an agent that is **Waiting for Approval**. Herdr rejects a prompt to such an agent, and answering an approval prompt is the human's call.

## Considered Options

- **Read-only**: rejected, because the Facilitator would have no way to keep a record of what it has already escalated, and so could not avoid repeating itself.
- **May also change status** (for example, unblock once an impediment looks resolved): rejected. Whether an impediment is really gone is a judgement for the Developer Agent or the human, and an automated status change would also skew flow metrics and the impediment log.
- **Unrestricted** (ordering the backlog, planning sprints): rejected. Ordering the Product Backlog is the Product Owner's accountability, and the Product Owner is always a human.

## Consequences

- The first Facilitator is purely rule-based (thresholds and state checks, with no LLM). Any later LLM-backed facilitation, such as drafting a retrospective or nudging refinement, stays within the same boundary.
