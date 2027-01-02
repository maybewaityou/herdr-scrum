# herdr-scrum

A personal Scrum board for agent work: one human, a team of coding agents, and the Scrum framework that keeps their work inspectable.

## Language

### Boards

**Board**:
The single Product Backlog, Product Goal and Sprint history for one git repository; one repository has exactly one **Board**.
_Avoid_: Project

**Current Work**:
What a **Board** shows unless the human chooses otherwise: every unfinished item, and what the active Sprint has completed or cancelled.
_Avoid_: Default view, active items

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
A coding agent that does the work of an item in the Sprint Backlog, as one of the Scrum Developers. While it only waits for the checks of its item, or for a command that it has told the board of, it has not stopped.
_Avoid_: Worker, coding bot

**Reviewer**:
An agent, never the item's own **Developer Agent**, that judges an item in Review against its acceptance criteria and the Definition of Done. While it only waits for a test that it runs, it has not stopped.
_Avoid_: Review agent, checker

**Finalizer**:
The agent that tests an accepted item's work together with its **Base Branch** and, if that passes, has it merged there. If not, it says whether the item has to change. It does not test a commit again that has passed the Definition of Done checks and already contains the **Base Branch**. While it only waits for a test that it runs, it has not stopped, and its item keeps its place before the **Merge Queue**.
_Avoid_: Merge agent

### Delivery

**Acceptance Criterion**:
One condition that a single item has to meet: a list item in its acceptance criteria, or the whole text if there is no list. The **Reviewer** gives a verdict on each. What every item has to meet is the Definition of Done.
_Avoid_: Requirement, check, test case

**Kind**:
What kind of work an item is. Every item has exactly one. In Chinese it is 类型. There are six, and the board calls some of them otherwise than the commands and the database do:
- `story`, on the board feature (功能): something that users can do or see afterwards, and could not before.
- `bug`, on the board fix (修复): something that does not work as it should.
- `infra` (基建): a change to what the work itself needs, such as tools, CI, builds and deployment.
- `task` (任务): work that is none of the others.
- `spike` (调研): an investigation, whose result is an answer.
- `improvement`, on the board improve (改进): a change to how the team works, such as an **Action Item**.
_Avoid_: Type, category

**Difficulty**:
How hard it is to get an item right: easy, medium or hard. The points say how much work it is, which is something else. The human or the agent that writes an item may leave it out; the item then counts as medium. In Chinese it is 难度, with 简单, 中等 and 困难.
_Avoid_: Complexity, size, effort, level

**Unsaved Text**:
What the human wrote about an item or a Retrospective, in their editor or for an item also in the form on the board, that is not saved yet. It is kept in a file, and the next edit of the same thing goes on from it, wherever that is.
_Avoid_: Draft, backup, temporary file

**Text Box**:
Where the human writes and changes a text of several lines on the board itself, over the form, the planner or the Retrospective that the text belongs to. Done puts the text there and submits nothing. In Chinese it is 多行输入框.
_Avoid_: Editor (that is the human's own program, such as Neovim), text area, popup

**Base Branch**:
The branch an item's work starts from and is merged back into, fixed when the item is started.
_Avoid_: Merge target, target branch

**Preparation**:
What makes an item's worktree ready before its **Developer Agent** starts: files that Git ignores are copied in, then the **Board**'s setup command runs. Without it, no agent starts.
_Avoid_: Bootstrap, provisioning, init

**Completion Report**:
A **Developer Agent**'s statement that its work on an item is finished, with a summary of what it did.
_Avoid_: Final summary, handoff

**Steps**:
What the **Developer Agent** itself says about how many steps its work on an item is divided into, and how many of them are done, such as 2/5. They are neither points nor an **Acceptance Criterion**, and prove nothing. Each round of work begins without any. In Chinese it is 步骤.
_Avoid_: Progress (**Saved Progress** is something else), percentage, tasks

**Review Stage**:
One of the things that stand between an item in Review and Done: the checks, the review, and the acceptance with the merge. A **Board** has only those that its settings ask for. The first two count for one commit, and all of them only for one visit to Review. In Chinese it is 阶段.
_Avoid_: Step (**Steps** are what a **Developer Agent** says), phase, gate

**Follow-up**:
A suggestion or limitation that a **Reviewer** or **Developer Agent** leaves on an item because it is worth handling later, but does not stand in the way of accepting the item. The human puts it into the Product Backlog as an item of its own or dismisses it. No work waits for that, so it is never **Your Turn**. In Chinese it is 遗留事项.
_Avoid_: Suggestion, known issue, TODO

**Fallback Reviewer**:
The **Reviewer** of the kind that the settings name for the time in which the configured one is short of its quota: it has used 90% of it or more, or cannot work any more. The quota is looked up for every review, so nobody switches back. In Chinese it is 兜底审核者.
_Avoid_: Backup agent, secondary reviewer, failover

**Automatic Review**:
The unattended cycle that checks an item in Review, has a **Reviewer** judge it and returns it for **Rework** a limited number of times. After an **Automatic Acceptance** it also returns an item that cannot be merged without a change. Acceptance is left to the human, unless the **Board** has **Automatic Acceptance**.
_Avoid_: Autopilot, auto-accept

**Automatic Acceptance**:
The acceptance of an item because a **Reviewer** approved it, without the human. It covers only the commit that was reviewed, and takes the same way to Done as an acceptance by the human.
_Avoid_: Auto-merge, auto-done, autopilot

**Merge Queue**:
The accepted items of a **Board** that wait to be merged, in the order in which they were accepted, because the Board merges one item at a time. An item in it stays in Review, but it is not **Your Turn**: its **Finalizer** starts by itself when its turn comes. In Chinese it is 合并队列.
_Avoid_: Merge train, merge lock, backlog of merges

**Prepared Ahead**:
Said of the next item in the **Merge Queue** if a **Finalizer** has merged and tested it on top of the item that is still being merged, in a checkout of its own. It only counts if the **Base Branch** becomes exactly what was tested; then nothing but the merge is left. Until that is known, it is no failure of the item if something goes wrong. In Chinese it is 提前准备.
_Avoid_: Speculative merge, preparation (that is what makes a worktree ready), pre-merge

**Extra Changes**:
What a merge commit changes in files that Git merges without a conflict, so that it is not about resolving one. They are merged like the rest. Only a merge commit that is newer than the acceptance is looked at, and the history of the item names the files. They are never **Your Turn**. In Chinese it is 额外改动.
_Avoid_: Evil merge, foreign changes, smuggled changes

**Push**:
Sending the commits of the **Base Branch** that a remote lacks to it, from the **Main Machine** and after the human has confirmed this one push. It is the last step of the way of an item, after Done, and the only one that others see. It never happens by itself and is never forced. In Chinese it is 推送.
_Avoid_: Publish, release, deploy, sync (that is about agents and the **Hub**)

**Start Queue**:
The Ready items of a **Board** that a human wants done and whose agents start by themselves, each once everything it depends on is Done and merged into its **Base Branch**, and its **Machine** has room. If that is another one, it also has to be Online, and the item is dispatched to it. The human puts them there; the program never does. For an item without a Machine there may be a **Queue's Choice**. An item in it stays Ready, but it is not **Your Turn** unless its agent could not be started, which also takes it out of the queue. In Chinese it is 启动队列.
_Avoid_: Autostart, scheduler, backlog of starts

**Check Round**:
One run of the commands in the Definition of Done for an item, started by its **Developer Agent** before the **Completion Report**, by **Automatic Review** or by the human. Its results count for the commit that was checked, and what has passed there does not run again.
_Avoid_: CI run, build, test run

**Check Queue**:
The runs of checks on one computer, of all its boards, in the order in which they came, once the human has set how many may go on at a time. It has the **Check Rounds** and the acceptances that still have something to check. An item in it stays in its column, is not **Your Turn**, and its agent has not stopped. In Chinese it is 校验队列.
_Avoid_: CI queue, job queue, pending checks

**Rework**:
The return of an item from Review to In Progress, with the reasons it was not accepted or could not be merged, for a **Developer Agent** to address. An item that is at another **Machine** goes back there, and the **Dispatch** goes on. If that Machine is **Away**, the item goes on at another one.
_Avoid_: Changes requested, retry, reopen

**Earlier Work**:
What somebody has done on an item before it is started again: the commits on its branch that the **Base Branch** lacks, and the changes that nobody has committed. The next **Developer Agent** goes on with it, also at another **Machine**. After a **Rework** it is just the work. In Chinese it is 已有的进度.
_Avoid_: Progress, partial work, checkpoint, WIP

**Leftover Program**:
A program that a **Developer Agent**, **Reviewer** or **Finalizer** has started in the background and that still runs when the board ends the agent. It ends with the agent, but only if it is certain that the agent has started it; the human hears of any other. While the item is in Review, nothing is left over yet: the human may want to try it. In Chinese it is Agent 留在后台的程序.
_Avoid_: Orphan, zombie, child process, stray process

**Your Turn**:
When an item cannot go on until the human acts: it waits to be accepted, its agent is stuck or has stopped, one of its agents is **Waiting for Approval**, or **Automatic Review**, **Automatic Acceptance**, the merge or a start from the **Start Queue** could not finish. What the human did themselves, such as blocking the item, does not make it their turn. The human is notified of each such event once; the board counts the items for as long as they wait.
_Avoid_: Attention needed, alert, action required

### Machines

**Machine**:
A computer of the human that is connected to the **Hub** under a name of its own. An item can be assigned to one, and its **Developer Agent** then works there. An item of a **Shared Board** that nobody has assigned gets the **Main Machine** once the work on it begins there; the history then says started on, not assigned to. In Chinese it is 机器.
_Avoid_: Worker, node, host, device

**Machine Priority**:
How early a **Machine** is to be considered when somebody chooses one for an item: 1 is the first and 5 the last, as for items, and without a setting it is 3. The human sets it on the **Main Machine**, and the **Queue's Choice** goes by it. In Chinese it is 机器优先级.
_Avoid_: Weight, rank, order

**Machine Alias**:
A name that the human gives a **Machine** so that the board shows it that way instead of its name, such as `M6 主机`. It is only for display: commands, settings, the history of an item, task briefs and messages between **Machines** keep the real name, and take no alias as input. A **Joined Board** has those that are set on its **Main Machine**, which come with the **Board Copy**. In Chinese it is 机器别名.
_Avoid_: Display name, nickname, label

**Machine Colour**:
The colour in which the board shows a **Machine**. The board gives each one of six by their names, and the human can choose another one in the settings of the **Main Machine**, by its name or as `#rrggbb`. That changes the colour of no other **Machine**. As the **Machine Alias**, a chosen one comes to a **Joined Board** with the **Board Copy**, and each computer shows a name such as `violet` in its own theme. In Chinese it is 机器颜色.

**Queue's Choice**:
The **Machine** that the **Start Queue** finds for an item which the human has not given to one: by **Machine Priority**, among those that get new items, are not **Away**, have joined the board, are Online, have room and take its **Difficulty**. It is made when the item is dispatched or started, and then stays, also if it is the **Main Machine**. Until then the interface shows which one it would be now. The human asks for it in the settings or when they queue the item, and an item above the **Difficulty Limit** of the **Main Machine** is always up to it; otherwise the item starts on the **Main Machine**. In Chinese it is 由队列选机器.
_Avoid_: Load balancing, scheduling, auto-assignment

**Excluded Machine**:
A **Machine** that gets no new items, because the human has said so in the settings of the **Main Machine** (`assign = false`). No item can be assigned to it or started on it, and it is never the **Queue's Choice**. What is at work there goes on until it is Done or taken back. The interface says that it gets no new items. In Chinese it is 不分配的机器.
_Avoid_: Disabled machine, paused machine, drained, blocked

**Difficulty Limit**:
The hardest **Difficulty** that a **Machine** takes, as the human has set it on the **Main Machine** (`max_difficulty`); without it, a Machine takes all. No harder item can be assigned to it or started on it, nor is it the **Queue's Choice** for one. What is at work there goes on. The interface says up to medium. In Chinese it is 难度上限.
_Avoid_: Skill, capability, strength, maximum level

**Away**:
What a **Machine** is that the human has sent away for a while, for example to take it along: it gets no new items until they say that it is back. What is not finished there is handed over, unless the human wants it to be finished there. Unlike **Offline**, it is what the human has said and not what the **Hub** has seen, and unlike an **Excluded Machine** it is no setting. In Chinese it is 离开.
_Avoid_: Out, on leave, in maintenance, drained

**Hand-over**:
Taking an item from a **Machine** that is **Away**, or **Offline** for longer than the human wants to wait, so that another one goes on with it. It is a **Take Back**, after which the item goes before all others in the **Start Queue** and waits for the last **Saved Progress** for two minutes at most. By itself this only happens to a **Queue's Choice**, and only at a Machine for which the human has set it. An item that no other Machine takes is never handed over. In Chinese it is 转交.
_Avoid_: Failover, migration, reassignment, transfer

**Main Machine**:
The one **Machine** on which a **Shared Board** can change, and on which its items are reviewed, accepted and merged. In Chinese it is 主机.
_Avoid_: Server, master, primary

**Hub**:
The service through which **Machines** see the same **Board** and pass **Dispatches**, reports and commits to each other. It keeps and forwards them, and decides nothing. In Chinese it is 同步服务.
_Avoid_: Server, backend, cloud

**First Machine**:
The **Machine** that made the key with which all of them sign what they send each other. Only it can add and remove others. There is one at a time, and it need not be a **Main Machine**. In Chinese it is 第一台机器.
_Avoid_: Admin, owner, root machine

**Connection Code**:
What makes a computer a **Machine**, in one text to paste: the address of the **Hub**, the name of the **Machine**, its token and the signing key. Whoever has it can act as that **Machine**. The code of the **First Machine** comes from the **Hub**, which never sees the key, so it has none. In Chinese it is 连接码.
_Avoid_: Invitation link, password, pairing code

**Shared Board**:
A **Board** that the human has chosen to show on other **Machines**. Any other board never leaves its computer. In Chinese it is 共享看板.
_Avoid_: Remote board, team board, public board

**Board Copy**:
A **Shared Board** as it was at one moment, which its **Main Machine** signs and gives to the **Hub** so that the other **Machines** can show it. Nothing in it can be changed. As long as one of them looks at the board and nothing changes, the **Main Machine** confirms that its last copy is still the newest. The interface just says copy. In Chinese it is 副本, and to confirm is 确认.
_Avoid_: Snapshot, replica, mirror

**Replaced Copy**:
A **Board Copy** that is not the newest any more. The **Hub** keeps it for a few minutes, so that a **Machine** with a slow connection can finish getting it. In Chinese it is 换下来的副本.
_Avoid_: Old copy, previous version, history

**Joined Board**:
A **Shared Board** that a **Machine** other than its **Main Machine** shows from a **Board Copy**, in its own clone of the repository. It is read-only there, unless the **Main Machine** lets that **Machine** send **Change Requests**, and nothing happens to its items by itself. In Chinese it is 已加入的看板.
_Avoid_: Remote board, linked board, subscribed board

**Message**:
What one **Machine** tells another about a **Shared Board** through the **Hub**, signed by the one that sends it. One of the two is always the **Main Machine**. Each takes effect once, or not at all if it comes too late. In Chinese it is 消息.
_Avoid_: Event, command, notification

**Dispatch**:
What hands an item from the **Main Machine** to another **Machine**: its text, the commit to start from and the Definition of Done. It lasts until the item is Done or cancelled, is taken back or is dispatched again. What the **Machine** reports about an earlier one has no effect. In Chinese it is 派发.
_Avoid_: Order, job, assignment

**Take Back**:
Ending a **Dispatch** so that the item is Ready on its **Main Machine** again and can be started anywhere. The human does it for one item, or for all that are not finished by closing the **Sprint**. The commits of its **Saved Progress** then go on the branch of the item. The other **Machine** stops the agent once it hears of it, sends the last state if it was online, and keeps everything itself. In Chinese it is 收回.
_Avoid_: Recall, revoke, withdraw, reclaim

**Saved Progress**:
How far the work on an item at another **Machine** had come at one moment, as its **Main Machine** keeps it: the commits, and what was not committed yet. There is only the newest one, apart from the branch of the item, and a **Completion Report** ends it. Once the item is taken back, it is **Earlier Work** for the next agent. In Chinese it is 存下的进度.
_Avoid_: Checkpoint, snapshot, draft, partial report

**Bundle**:
The commits of a branch that another **Machine** lacks, in one file on its way there through the **Hub**. What arrives is checked and kept apart from the branches, so receiving it changes the work of nobody. In Chinese it is 提交包.
_Avoid_: Patch, archive, package

**Received Commits**:
The commits on the **Base Branch** of a **Machine** that have come from the **Main Machine**. The program remembers which they are, so that after the history was rewritten there it can tell them from the human's own. In Chinese they are 来自主机的提交.
_Avoid_: Synced commits, upstream commits, foreign commits

**Hidden Change**:
A change to a file that `git status` does not show, because the human has told Git so with `--skip-worktree` or `--assume-unchanged`. It counts as an uncommitted change if the **Main Machine** has changed the file too. In Chinese it is 藏起来的改动.
_Avoid_: Ignored change, local override, invisible file

**Offline**:
The state of a **Machine** that the **Hub** has not heard from for two and a half minutes. It says nothing about the agents there, which may be at work. In Chinese it is 离线.
_Avoid_: Gone, dead, down

**Focus Request**:
What one **Machine** asks another through the **Hub** when a human wants to see an agent that is there: that Herdr moves its focus to it. The **Main Machine** passes on what is for a third one. It has an effect for 30 seconds only, moves the focus once at most, and changes neither the item nor its history. In Chinese it is 跳转请求.
_Avoid_: Remote focus, jump command, ping

**Change Request**:
What one **Machine** asks the **Main Machine** of a **Shared Board** through the **Hub** when a human there wants to change an item: a single action, such as accepting it, with what they saw when they decided. The **Main Machine** does it by its own rules, if the human has allowed this for that **Machine** in its settings (`may_change`). It has an effect for 30 seconds only, is carried out once at most, and is refused if the item is not as they saw it any more. The history of the item names the **Machine**. It never starts an agent of its own accord. In Chinese it is 修改请求.
_Avoid_: Remote command, remote write, proposal

**Live Connection**:
A process that keeps a **Machine** connected to the **Hub**, so that what happens elsewhere arrives within seconds. The operating system keeps it running, next to the **Background Timer**, which does the same once a minute without it. In Chinese it is 实时连接.
_Avoid_: Daemon, listener, socket, sync process

**Late**:
What a **Machine** is that is online, but has had no **Live Connection** for two minutes: what happens elsewhere reaches it up to a minute later, and its items begin later. It counts as online all the same, and nothing is decided by it. In Chinese it is 最多晚一分钟.
_Avoid_: Slow, lagging, degraded

### Facilitation

**Impediment**:
A blocker someone declared on an item, with a reason, that stops its progress until it is removed.
_Avoid_: Blocked by human

**Waiting for Approval**:
The state of a **Developer Agent**, **Reviewer** or **Finalizer** halted at an approval or question prompt, unable to continue until a human answers it. The item is in the Blocked column for that long, and then where it was. In Review only its column changes and not its status, so nothing about its **Review Stages** is lost.
_Avoid_: Blocked by agent, agent blocked

**Background Timer**:
What has the operating system sync every **Board** once a minute and run the **Facilitator**, whether or not anyone has a board open.
_Avoid_: Daemon, watcher, cron job

**Escalation**:
A **Facilitator** notice that brings an **Impediment** or a **Waiting for Approval** to the human after it has lasted past its threshold.
_Avoid_: Alert, nudge

### Inspection

**Held**:
What a Sprint Review or Retrospective is once the human has written its document or decided to keep the one there is. Printing or drafting one does not count.
_Avoid_: Done, finished

**Retro Draft**:
The planner's proposal of what to note in a Retrospective. It becomes part of the document only after the human has edited it.
_Avoid_: Generated retro, AI summary

**Flow report**:
How long the stages of a sprint's done items took: development, review and rework, merge and
queue, and the total, with reworks, by machine, and how fast merges go while another item waits.
A stage an item did not go through is not counted. In Chinese it is 流动报告.
_Avoid_: Efficiency report, timing report

**Action Item**:
An improvement the human chose in a Retrospective and put into the Product Backlog. What a **Retro Draft** proposes is not one yet.
_Avoid_: Suggestion, todo, **Follow-up**
