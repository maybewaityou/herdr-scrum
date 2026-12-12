# herdr-scrum

A personal Scrum board for agent work: one human, a team of coding agents, and the Scrum framework that keeps their work inspectable.

## Language

### Boards

**Board**:
The single Product Backlog, Product Goal and Sprint history for one git repository; one repository has exactly one **Board**.
_Avoid_: Project

### Accountabilities

**Product Owner**:
The human accountable for the **Board**'s value: the Product Goal and the order of the Product Backlog. Never delegated to an agent.
_Avoid_: PO agent

**Scrum Master**:
The human accountable for the Scrum team's effectiveness. Agents may carry out facilitation on the **Scrum Master**'s behalf, but the accountability stays with the human.

**Facilitator**:
The automated role that carries out Scrum Master facilitation on a **Board**: it watches, reminds, reports and escalates, but never changes status, order, estimates or Sprint scope.
_Avoid_: SM agent, Scrum bot, Coach

**Developer Agent**:
A coding agent that does the work of an item in the Sprint Backlog, as one of the Scrum Developers.
_Avoid_: Worker, coding bot

### Facilitation

**Impediment**:
A blocker someone declared on an item, with a reason, that stops its progress until it is removed.
_Avoid_: Blocked by human

**Waiting for Approval**:
The state of a **Developer Agent** halted at an approval or question prompt, unable to continue until a human answers it.
_Avoid_: Blocked by agent, agent blocked

**Escalation**:
A **Facilitator** notice that brings an **Impediment** or a **Waiting for Approval** to the human after it has lasted past its threshold.
_Avoid_: Alert, nudge
