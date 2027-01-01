# Facilitator、通知与后台定时任务

[← README](../README.zh-CN.md) · [English](facilitator-and-notifications.md) | **简体中文**

## Facilitator(推动者)

Facilitator 在后台代行 Scrum Master 的推动工作:没人盯着看板时,
卡住的 Agent、当天的进展和该开的 Scrum 事件也不会被漏掉。它只通知人并记录自己的事件,
目前不给 Agent 发消息,并且从不改变工作项的状态、顺序、点数或冲刺范围
([ADR 0001](adr/0001-facilitator-never-decides.md);术语见
[`GLOSSARY.md`](../GLOSSARY.md))。默认关闭:

```toml
[facilitator]
enabled = true
standup_at = "09:00"         # 本机时区;"off" 关闭站会摘要
approval_after_mins = 10     # Waiting for Approval 多久后升级
impediment_after_hours = 4   # Impediment 多久后升级
aging_after_hours = 48       # In Progress / Review 停留多久后提醒一次;0 关闭
refine_below = 3             # 可以开始的 Ready 工作项少于多少时提醒整理 Backlog;0 关闭

# 每项设置都可按看板覆盖,未写的字段沿用全局值。
[boards.my-repo.facilitator]
standup_at = "off"
```

它是每次同步的最后一步,所以需要有东西定期同步:用 `herdr-scrum watch install` 安装
[后台定时任务](#后台定时任务)即可。`sync --watch` 运行期间也会运行它,单次 `sync` 则运行一次。
它们可以同时运行,不会重复提醒。如果某个看板开启了 Facilitator,却既没有定时任务也没有
`sync --watch` 在运行它,`doctor` 会给出警告。

不管 `[notifications] enabled` 是否开启,它都会发出自己的[通知](#通知)。归档的看板不再收到 Facilitator 的提醒,也不再收到关于其工作项的桌面通知。

- **Escalation(障碍升级)**:Agent 处于 Waiting for Approval 满 10 分钟时升级,每段等待只通知一次
  (Agent 恢复后重新计时)。它可以是 Developer Agent、审核者或 Finalizer,工作项这时
  [在 Blocked 列](working-with-agents.zh-CN.md#agent-在-review-里等你)。Impediment(`item block --reason`)满 4 小时升级,此后每 24 小时
  最多一次。每次升级记为 `escalated` 工作项事件,`report impediments` 与 `retro write` 会统计。
  Developer Agent 在另一台机器上时,提醒会[写明那台机器](machines.zh-CN.md#agent-在另一台机器上工作时)。
- **WIP 老化**:工作项在 In Progress 或 Review 停留满 48 小时(`aging_after_hours`)后提醒一次,
  每次进入该状态只提醒一次;离开再回来重新计时,`0` 关闭提醒。停留时长与 `report aging` 用同一段代码,
  只看这两个状态,Blocked 已有 Escalation。工作项的审核、校验或合并正在自动进行或排队时不提醒,
  因为那时不需要人。提醒写明工作项、状态、已停留多久和所在机器,桌面通知里机器名用别名,
  并记为一条 `escalated` 工作项事件。它从不移动工作项,也不给 Agent 发消息。
- **Backlog 细化**:有进行中的冲刺时,可以开始的 Ready 工作项少于 `refine_below`(默认 3,`0` 关闭)
  而 Backlog 里还有工作项时,每天提醒一次。「可以开始」和 `item list --ready` 一样:依赖都已完成、取消或归档,
  且不在启动队列里、不在去另一台机器的路上、也没有分配给其他机器。提醒写明有几项 Ready 可以开始、
  Backlog 里有几项;设置了 Definition of Ready 时,还写明其中几项不满足,以及优先级最高的三项
  各缺什么,并写出编号、标题和 `herdr-scrum item refine` 命令。它只发给最近 7 天有工作项活动的看板,
  归档的看板不提醒,并且和其他每日提醒一样记在看板级标记里。它只提醒:不移动、不改写、不启动工作项,
  也不运行 `item refine`。
- **机器离线**:一台[机器](machines.zh-CN.md#机器离线时)离线满 30 分钟,而看板上有工作项正在它上面进行
  (In Progress)、阻塞(Blocked),或[排队等着在那里启动](machines.zh-CN.md#给其他机器的工作项排队)时,发一条通知,列出所有这些工作项。机器恢复后再次离线时重新计时,
  在那之前不重复提醒。同步服务自己没有运行时,收不到任何机器的消息,所以同步刚发现一台机器离线时,
  先给它两分钟报到。共享看板只由主机提醒。
- **每日站会**:到 `standup_at` 后发一条围绕 Sprint Goal 的摘要通知(目标项完成数、未完成目标项、
  进行中 / 审核中 / 阻塞数)。错过时间点(如机器睡眠)则当天下一次轮询补发;每天最多一次,
  无活跃冲刺时不发。不落盘,全文用 `herdr-scrum standup` 查看。
- **事件节奏**:活跃冲刺最后一天的前一天提醒(错过则在最后一天提醒)。过了最后一天,每天提醒一次,
  直到你关闭或取消这个冲刺;设置了 `[sprint] auto_close = true` 时由同步关闭它,不提醒。冲刺关闭后第二天起,
  每天提醒尚未举行的 Sprint Review(`sprint review`)与 Retrospective(`retro write`);
  提醒正文照原样写出冲刺名,显示的命令里只在 shell 需要时为 `--sprint` 加引用:
  普通的冲刺名写成 `--sprint S1`,含空格或引号的名字仍作为一个词。
  取消的冲刺只提醒 Retro;下一个冲刺开始后不再提醒,也不阻止开新冲刺。无活跃冲刺时每天提醒一次,
  并写出 `[keys]` 中 `planner` 实际绑定的按键来规划下一个冲刺;没有绑定时只写 `herdr-scrum sprint start` 命令。
  无活跃冲刺时的提醒仅发给近 7 天内有过工作项活动的看板。

无论用 CLI 还是 TUI,写入 Sprint Review 或 Retrospective 的文档时,都会在冲刺上记录举行时间
(`review_held_at`、`retro_held_at`)。只输出或只起草不算举行;文档已存在而没有写入也不算,
除非你在 TUI 中选择保留它。哪些提醒已发送记录在单独的表中,不进备份。`doctor` 会校验 `[facilitator]`,并写出哪些看板的设置和全局不同、不同在哪里。

## 通知

桌面通知表示:没有你,工作项就无法继续。Agent 或自动审核会接着处理的事(例如报告完工后自动开始审核)不通知,你自己做的事也不通知。看板的标题栏始终显示[有几项在等你](board.zh-CN.md#轮到你)。通知由两个开关控制:

| 通知什么 | 由哪个开关控制 |
|---|---|
| 工作项审核通过,等你接受(由 `auto_done` 接受时不通知) | `[notifications] enabled` |
| Agent 报告完工(接下来由自动审核处理时不通知) | `[notifications] enabled` |
| Agent 没有报告就停下,或运行了 `item block` | `[notifications] enabled` |
| 自动审核停下,例如返工次数已用完 | `[notifications] enabled` |
| 你自己发起的审核被驳回,或没有结论就结束 | `[notifications] enabled` |
| 接受后合并失败([自动退回给 Agent](review-and-merge.zh-CN.md#unmerged),或[先审核新的内容](review-and-merge.zh-CN.md#reported-during-a-merge)时不通知),或[自动接受](review-and-merge.zh-CN.md#自动接受automatic-acceptance)没能接受审核通过的工作项 | `[notifications] enabled` |
| 收尾 Agent [没有结果就停下](review-and-merge.zh-CN.md#收尾-agent-没有结果就停下) | `[notifications] enabled` |
| [启动队列](working-with-agents.zh-CN.md#排队启动)里的工作项没能启动 | `[notifications] enabled` |
| 工作项没能[在另一台机器上启动](machines.zh-CN.md#在另一台机器上启动工作项) | `[notifications] enabled` |
| [同步服务](machines.zh-CN.md#出问题时)不再接受这台电脑、直接拒绝请求、不是 herdr-scrum 的同步服务,或者两者之一版本太旧 | `[notifications] enabled` |
| 机器之间的一条[消息](machines.zh-CN.md#机器之间的消息)在途中被改过、被同步服务拒绝,或者丢失了附带的文件 | `[notifications] enabled` |
| [其他机器做完的工作项](machines.zh-CN.md#其他机器做完的工作项)要等待,或者无法使用 | `[notifications] enabled` |
| 机器[离开](machines.zh-CN.md#带走一台机器)或[离线太久](machines.zh-CN.md#机器离线太久时),它的工作项转给了其他机器 | `[notifications] enabled` |
| 主机的版本太旧,不知道这台电脑[已经离开](machines.zh-CN.md#在要带走的机器上说) | `[notifications] enabled` |
| [退回给另一台机器](machines.zh-CN.md#退回返工)的工作项,那里没有人继续 | `[notifications] enabled` |
| 其他机器的工作项[已经完成](machines.zh-CN.md#工作项完成以后),但它的 worktree 或分支留在这台电脑上 | `[notifications] enabled` |
| [Agent 留在后台的程序](working-with-agents.zh-CN.md#agent-留在后台的程序)还在运行,因为结束不了,或者可能是你的 | `[notifications] enabled` |
| 你[发给另一台机器上的 Agent](machines.zh-CN.md#给那里的-agent-发消息) 的消息没有送到 | `[notifications] enabled` |
| 看板没有开启 Facilitator,Agent、审核者或 Finalizer 进入 Waiting for Approval | `[notifications] enabled` |
| Agent、审核者或 Finalizer 处于 Waiting for Approval 太久 | `[facilitator] enabled` |
| Impediment 持续太久、该开 Scrum 事件或每日站会、冲刺超期 | `[facilitator] enabled` |
| 工作项在 In Progress 或 Review 停留超过 `aging_after_hours` | `[facilitator] enabled` |
| 可以开始的 Ready 工作项少于 `refine_below` 而 Backlog 里还有工作项 | `[facilitator] enabled` |
| 有工作项正在进行或等着启动的机器离线满 30 分钟 | `[facilitator] enabled` |

- 两个开关默认都关闭。`[facilitator]` 可以按看板设置,并且需要[有东西定期同步](#facilitator推动者)。
- Agent 处于 Waiting for Approval 时,每次等待只通知一次:开启 Facilitator 时等它持续一段时间才通知,没有开启时马上通知,例如 `S-1 needs you: its Reviewer is Waiting for Approval`。
- 同一件事只通知一次,不管最先发现它的是事件钩子、后台定时任务、TUI 还是 `sync`,也不管在哪个 Herdr 会话里。Agent 的沙箱不让它的命令发通知时,由下一次同步发出。
- 需要你到另一台机器上处理时,通知会[写明那台机器](machines.zh-CN.md#agent-在另一台机器上工作时);机器设了[别名](machines.zh-CN.md#机器别名)时写别名。通知里的工作项标题和其他文字照原样保留。
- `sync --notify` 相当于只对这一次 `sync` 设置 `[notifications] enabled = true`。
- 超过一天的事不再通知。
- 通知标题为 `herdr-scrum · <看板>`,用 `[notifications] command` 发送;没有设置时,macOS 使用 `osascript`,Linux 使用 `notify-send`。发送失败时只有一条警告,其他事情照常进行。

```toml
[notifications]
enabled = true
# 可选:以 `<command> <title> <body>` 调用。
# 默认 macOS 使用 osascript,Linux 使用 notify-send。
command = "my-notifier"
```

## 后台定时任务

不由 Agent 触发的事需要定期同步:Facilitator、自动备份、所在 Herdr 会话[已经结束](working-with-agents.zh-CN.md#会话结束以后)的工作项,以及因为 Agent 悄悄消失,或[它的机器](machines.zh-CN.md#给其他机器的工作项排队)恢复在线而可以启动的排队工作项。后台定时任务每分钟做一次:

```bash
herdr-scrum watch install
```

安装后,launchd(macOS)或 systemd 用户定时器(Linux)每分钟启动一个很快结束的进程,以后每次登录也一样。它像 `sync --all-boards` 那样同步所有看板(包括自动备份),并在开启了 Facilitator 的看板上运行它。这台电脑连接了[同步服务](machines.zh-CN.md)时,它接着告诉同步服务这台电脑在线,取得其他机器的情况,收发消息,并发送有人正在看的[共享看板](machines.zh-CN.md#共享看板)的副本。[属于其他机器](machines.zh-CN.md#在另一台机器上打开看板)的看板它不处理,只在它们在这里打开着时取得副本,并启动和同步在这台电脑上[替它们工作](machines.zh-CN.md#让-agent-在另一台机器上工作)的 Agent,把[这些 Agent 的状态](machines.zh-CN.md#agent-在另一台机器上工作时)告诉它们。每次都会重新读取配置,所以改动马上生效。

- 只需安装一次。插件更新后,它会改用新版本。
- `watch status` 显示它是否正常、上次什么时候运行、输出在哪里:macOS 是日志文件,Linux 是 journal。如果它不正常,`watch status` 和 `doctor` 会说明原因。
- Herdr 没有运行时,它不处理看板。这期间到点的站会摘要会在当天晚些时候补发。
- 它只询问一个 Herdr 会话:你在哪个会话里安装,就是哪个;在 Herdr 之外安装、又没有设置 `HERDR_SESSION` 时是默认会话。替其他机器工作的 Agent 也在这个会话里启动。Facilitator 会检查所有会话的工作项。
- 它按安装时那个 shell 的 `PATH` 查找 `herdr`、`git` 和你的通知命令。如果其中之一换了位置,重新运行 `watch install`。
- 在 Linux 上,用户定时器只在你登录期间运行;用 `loginctl enable-linger` 可以让它一直运行。

### 实时连接

定时任务每分钟询问一次[同步服务](machines.zh-CN.md)。有了实时连接,其他机器上发生的事,例如一台机器上线或离线,它的看板在这里打开着而有了改动,或者它的[基础分支](machines.zh-CN.md#每台机器上的基础分支)有了新提交,这台电脑几秒内就能知道。没有同步服务时,一切和以前一样。

这台电脑连接了同步服务时,`watch install` 会把它和定时任务一起装上。如果定时任务是先装好的,`hub connect` 会补上实时连接,并且说明这一点;它使用你运行 `hub connect` 的那个 shell 的 `PATH` 和 Herdr 会话。没有装过定时任务时,`hub connect` 什么都不装,只提醒你运行 `watch install`。

它是由 launchd 或 systemd 保持运行的一个进程:`herdr-scrum hub run`。它对同步服务做的事和定时任务一样,只是更早。它在运行时,定时任务就把这件事留给它;它没有运行时,仍由定时任务来做。

- 连接断开,或一分钟没有收到任何内容时,它会自己重新连接。两次尝试之间,开始时等一秒,之后逐渐延长,最长一分钟。
- 同步服务只对事件流永久拒绝、其余请求仍然正常时,实时连接会继续处理其他请求,并在 1 分钟后重新尝试事件流,之后每次的间隔加倍,最长 1 小时;事件流恢复以后,它会自己重新连上。`hub status` 发现同步服务应答正常时,它会马上重新尝试事件流。
- 同步服务永久拒绝其他请求时,例如临时的以外的其他 4xx,或者回答的不是 herdr-scrum 的同步服务,它会停止询问,并在 `hub status` 里说明原因和该做什么。运行 `hub connect` 或 `hub status` 以后它会继续;更新 herdr-scrum 后也会再试一次,如果同步服务仍然拒绝,它就保持停止,直到下一次更新。被撤销的连接要等新的连接码。
- 更新以后,它几秒内就会结束,由 launchd 或 systemd 启动新版本。
- `watch status` 显示它是否在运行、日志在哪里;[`hub status`](machines.zh-CN.md#查看机器) 显示它是否连着,以及最近一次出了什么问题。
- 这台电脑在线但没有实时连接达到两分钟时,你的其他机器会[说明这一点](machines.zh-CN.md#查看机器)。
- `hub disconnect` 和 `watch uninstall` 会移除它。在 Linux 上,要让它在你没有登录时也运行,同样需要打开 linger。

### `sync --watch`

`sync --watch` 在运行期间做同样的事,间隔由你选(默认 10 秒,最小 1 秒;`--interval 5s`、`1m`、`1h`),并显示发生了什么:它会报告上次轮询之后由 Agent 引起的所有变化,包括钩子或 TUI 抢先写入的。输出已经没有人读时(例如 `sync --watch | head`),它就会结束,看板没有变化时也一样。看板被[删除](commands.zh-CN.md#删除看板)后,它会在下一次轮询时说明这一点,并以状态码 1 结束;要同步同一个仓库的新看板,需要重新运行 `sync --watch`。加上 `--all-boards` 时,它会继续同步现有的看板。
