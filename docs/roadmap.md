# herdr-scrum 路线图:补齐 Scrum 框架

> 基线:`0.2.0 / M7+`(commit `30632e3`),撰写于 2026-12-11。
> 对照标准:[Scrum Guide 2020](scrum-guide-2020.zh-CN.md)。
> 本文是规划,不代表承诺;每个里程碑完成后请同步更新 `CHANGELOG.md` 与本文的勾选状态。
> 进展(2027-01-02):M8–M11、M12(Facilitator)第一批与第 5 节的技术债已随 `0.3.0` 发布(schema v20)。
> M13(见 [Sprint Review](review/m13-safe-start-and-merge.md))到 M19 和 M20 的第一部分已随 `0.4.0` 在 2027-01-01
> 发布(schema v73),M20 的第二部分已随 `0.5.0` 在同一天发布(schema v80)。`0.5.0` 之后完成的内容已随 `0.6.0`
> 在 2027-01-02 发布(schema v82),见 M20 一节;每个版本的改动见 [CHANGELOG](../CHANGELOG.md)。
> `0.6.0` 之后完成的内容属于下一个版本;之后的候选见第 7 节。
> 第 2 节「基线」列保留撰写时的状态,「现在」列为 M11 之后的状态。

## 1. 定位

herdr-scrum 是**个人 + Agent** 的 Scrum 看板:人承担 Product Owner 与 Scrum Master 的职责,
编码 Agent 承担 Developers 的大部分执行工作。因此本路线图优先补齐「让 Agent 交付可检视、可验证」
的部分,而不追求多人协作与角色权限。

## 2. 现状对照

按 Scrum Guide 2020 的「3 个职责 + 5 个事件 + 3 个工件(各带 1 个承诺)」逐项对照:

| Scrum 要素 | 基线(`0.2.0 / M7+`) | 基线结论 | 现在(M11 之后) |
|---|---|---|---|
| **Product Backlog** | Backlog 列、优先级 + rank 排序、标签、父子层级、依赖 | ✅ 已具备 | ✅ 不变 |
| └ 承诺:**Product Goal** | 无 | ❌ 缺失 | ✅ `boards goal`,保留历史;注入规划器与 Sprint Review(M10) |
| **Sprint Backlog** | 冲刺归属、容量(`capacity_points`)、WIP 限制 | ✅ 已具备 | ✅ 不变 |
| └ 承诺:**Sprint Goal** | `sprints.goal` 自由文本 | ⚠️ 不可追踪:工作项与目标无关联,关闭冲刺时不评估是否达成 | ✅ `goal_item` + `sprint close --goal-met`,站会与速率报告追踪(M8) |
| **Increment** | 无。finalize 会合并分支,但没有沉淀成「本冲刺交付物」 | ❌ 缺失 | ✅ `sprint review` 增量说明 + 可选 `sprint/<name>` tag(M9) |
| └ 承诺:**Definition of Done** | 无。Done 仅依赖人工确认 / Agent 审核结论 | ❌ **最关键缺口** | ✅ `[dod]` 门禁:简报、审核结论、Done 前检查(M8) |
| **Sprint** | Planned / Active / Closed;关闭时未完成项回 Backlog | ⚠️ 不能取消冲刺;过期后无持续提醒 | ✅ `sprint cancel`、过期提醒与可选自动关闭(M11) |
| **Sprint Planning** | TUI 规划器(`G`)、`plan` JSON、需求文档、容量 | ✅ 强项;缺基于历史速率的承诺建议 | ✅ 基于近 N 个冲刺速率的容量建议(M11) |
| **Daily Scrum** | `standup` 报告(yesterday / today / blockers) | ⚠️ 按工作项罗列,未围绕 Sprint Goal 进度 | ✅ 「Sprint Goal 进度」一节 + 结构化障碍(M8 / M11) |
| **Sprint Review** | 无 | ❌ 缺失 | ✅ `sprint review`,反馈回流为 Backlog 项(M9) |
| **Sprint Retrospective** | `retro write` 生成 Markdown 模板 | ⚠️ 行动项只是 `- [ ]`,不入库、不跟进 | ✅ `improvement` 工作项 + `retro add-action`,规划器跟进(M9) |
| **Backlog Refinement** | 无专门支持 | ❌ 缺 Definition of Ready、估算辅助、拆分 | ✅ `[dor]`、`item refine`、`item estimate`(M10) |
| **职责**(PO / SM / Developers) | 单人;Agent 作为 Developers;工作项仅有 `agent_name` | ➖ 个人工具可不做 | ➖ 不变(见第 6 节) |
| 范围变更 | 事件日志未记录「加入/移出冲刺」 | ⚠️ 燃尽图无法区分「完成」与「范围变化」 | ✅ `added_to_sprint` / `removed_from_sprint` 事件 + burnup(M11) |
| 度量 | 燃尽 + 理想线、CFD、速率、前置/周期时间 | ✅ 已具备;缺预测与目标达成率 | ✅ 增加预测、目标达成、`report aging`、`report impediments`(M8 / M11) |

## 3. 缺口优先级

按「对 Agent 驱动的 Scrum 的价值」排序:

1. **Definition of Done** —— Agent 最大的风险是「自称完成」。DoD 给 review / finalize 门禁一份明确清单。
2. **Sprint Goal 可追踪** —— 让冲刺从「一堆任务」变成「一个目标」。
3. **回顾行动项闭环** —— 否则 Retro 只是文档。
4. **Sprint Review + Increment** —— 补上「检视成果 → 反馈进 Backlog」。
5. **Backlog Refinement / Definition of Ready** —— 规划器输入质量的上游保障。
6. **Product Goal** —— 为 Backlog 排序提供方向。
7. 冲刺取消、范围变更、过期提醒、预测 —— 完整性与度量。

## 4. 里程碑

每个里程碑可独立发布,按顺序推进。

### M8:质量承诺(DoD + Sprint Goal)

**目标**:每个 Done 的工作项都能说明「它满足了哪些完成标准」,每个冲刺结束都能回答「目标达成了吗」。

#### Definition of Done

- [x] 配置 `[dod]`,支持看板级覆盖:

  ```toml
  [dod]
  items = [
    { text = "单元测试通过", check = "cargo test" },
    { text = "无 clippy 警告", check = "cargo clippy -- -D warnings" },
    { text = "CHANGELOG 已更新" },
  ]
  enforce = "warn"   # off | warn | block
  ```

- [x] 任务简报模板新增 `{definition_of_done}` 占位符;内置简报(en / zh)默认包含,自定义模板省略时自动追加(与 `{commit_instructions}` 的处理方式一致)。
- [x] 审核简报要求审核 Agent 逐条给出 DoD 结论;`item review finish` 新增 `--dod-json`,结果记入审核轮次。
- [x] Review → Done 前运行带 `check` 的条目(worktree 模式在该检出内执行);失败时按 `enforce` 警告或拒绝,`--force` 可绕过并记录事件。
- [x] TUI 的 Done 确认框与详情面板显示 DoD 勾选状态;`item show --json` 输出 `dod`。
- [x] `doctor` 校验 `[dod]` 配置。

#### Sprint Goal

- [x] 工作项新增 `goal_item`(是否直接服务于 Sprint Goal);`item new/edit --goal-item`,规划器 JSON 计划支持同名字段。
- [x] `sprint close` 新增 `--goal-met yes|partial|no [--goal-note "..."]`,写入 sprint;TUI 的 `X` 关闭对话框同步询问。
- [x] `standup` 新增「Sprint Goal 进度」一节:目标项完成数 / 总数、未完成目标项及其阻塞。
- [x] `report velocity` 增加「目标达成」列;`retro write` 写入目标达成结论。

**涉及文件**:`config.rs`、`service/prompt.rs`、`domain/review.rs`、`commands/review.rs`、`service/finalize.rs`、`commands/sprint.rs`、`service/standup.rs`、`commands/report.rs`、`store/migrations.rs`、`tui/app.rs`、`tui/ui.rs`。

**验收**:配置 `enforce = "block"` 且 `cargo test` 失败时,`item move S-1 done` 被拒绝并给出失败条目;`--force` 可通过并留下事件。

### M9:检视与改进闭环(Sprint Review + Increment + Retro)

**目标**:冲刺结束时有一份可检视的增量说明,反馈与改进项自动回到 Backlog。

#### Sprint Review 与 Increment

- [x] `sprint review [--sprint NAME]`:汇总本冲刺 Done 项、DoD 结论、finalize 事件中的合并 commit,生成 `docs/review/<sprint>.md`(增量说明)。
- [x] `sprint review --feedback "..."`(可重复)/ TUI 录入:每条反馈生成 Backlog 项,`external_ref = review:<sprint>`。
- [x] 可选 `[sprint_review] tag = true`(实现时改名,避免与 Agent 审核的 `[review]` 混淆):冲刺关闭时在 base 分支打 `sprint/<name>` tag,作为增量锚点。
- [x] 未满足 DoD 的项不进入增量说明,并在报告中单独列出(符合 Scrum Guide:「不满足 DoD 的工作不能在 Sprint Review 上展示」)。

#### Retro 闭环

- [x] 新增工作项类型 `improvement`(已定:选用工作项类型,可直接被规划器 `existing_key` 纳入冲刺),`retro add-action --sprint NAME "..."` 入库。
- [x] `retro write` 列出上一轮未完成的行动项。
- [x] 规划器的系统提示词包含未完成行动项,并建议至少纳入一项到新冲刺。

### M10:Backlog Refinement + Product Goal

**目标**:进入冲刺的工作项都「准备好了」,且 Backlog 有明确的长期方向。

- [x] **Product Goal**:看板级字段;`boards goal set "..."` / `boards goal show`;TUI 标题栏显示;注入规划器提示词与 `sprint review` 报告。支持「达成 / 放弃」后再设新目标,历史保留。
- [x] **Definition of Ready**:可配置条件(有验收标准、有估点、依赖已明确等)。不满足的项卡片标 `⚠ not ready`;移动到 Ready 时按 `enforce` 警告或拒绝。
- [x] **`item refine KEY`**:复用规划器的无头后端(只读),建议补全验收标准、估点、拆分方案;确认后写回,拆出的子项自动设置 `parent`。
- [x] **估算辅助**(可选):多个 Agent 背靠背估点,展示分歧,由人决定最终点数。

### M11:完整性与度量

- [x] **冲刺取消**:`sprint cancel --reason "..."`,新增 `SprintState::Cancelled`;未完成项回 Backlog,不计入速率。
- [x] **范围变更**:记录 `added_to_sprint` / `removed_from_sprint` 事件;燃尽图增加范围线(burnup);关闭摘要报告中途新增点数。
- [x] **时间盒**:过期冲刺在 TUI 与 `sync --watch` 中持续提醒;可选 `[sprint] auto_close = true`。
- [x] **预测**:`sprint start` / 规划器提示近 N 个冲刺平均速率作为容量建议。
- [x] **WIP 老化**:`report aging` 列出在 In Progress / Review 停留过久的项。
- [x] **障碍日志**(可选):Blocked 原因结构化、记录持续时长,在站会与回顾中汇总。

### M12:Facilitator(Agent 代行 Scrum Master 的推动工作)

**目标**:人不盯着看板也不会漏掉卡住的 Agent、当天的进展和该开的事件。
术语见 [`GLOSSARY.md`](../GLOSSARY.md),权限边界见
[ADR 0001](adr/0001-facilitator-never-decides.md):Facilitator 只推动、不决定。

**原则**:首批为纯规则(阈值 + 状态判断),不调用 LLM;规则写成纯函数(同
`domain::agent_sync_transition`),以 TDD 先固定行为。

#### 运行与配置

- [x] `[facilitator] enabled = true` 显式开启(默认关闭),作为 `sync --watch` 循环的一步运行。
- [x] `sync --watch --all-boards`:一个进程覆盖所有看板,通知带看板名。
- [x] `[facilitator]` 全部设置(`enabled`、`standup_at`、两个阈值)支持 `[boards.<slug>.facilitator]` 覆盖;时间按本机时区。
- [x] `doctor` 校验 `[facilitator]` 配置,并在未开启时提示开启方式。

#### Escalation(障碍升级)

- [x] **Waiting for Approval**(`blocked_by = agent`)持续 ≥ 10 分钟 → 通知人;每段等待只通知一次,Agent 恢复后重新计时。**从不**向该 Agent 发消息。
- [x] **Impediment**(`item block --reason`)持续 ≥ 4 小时 → 通知人;此后每 24 小时最多重复一次。
- [x] Escalation 记为工作项事件,`report impediments` 与 `retro write` 可统计。
- [x] 与现有 `--notify` 共存:即时通知报告「发生了」,Escalation 报告「已持续多久」,不重复同样内容。
  (M14 起,开启 Facilitator 的看板上 Waiting for Approval 只由 Escalation 通知。)

#### 每日站会

- [x] 每天 `standup_at` 发一条系统通知摘要(围绕 Sprint Goal 进度),不落盘;全文由 `standup` 动作查看。
- [x] 错过时间点(如机器睡眠)则当天下一次轮询补发,每天最多一次;无活跃冲刺时不发。

#### 事件节奏

- [x] 冲刺到期前一天提醒。
- [x] 冲刺上记录 Sprint Review / Retro 的举行时间(由 `sprint review`、`retro write` 写入)。
- [x] 冲刺关闭后第二天起,每天提醒尚未举行的 Review / Retro;取消的冲刺只提醒 Retro;下一个冲刺开始后不再提醒上一个;不阻止开新冲刺。
- [x] 无活跃冲刺时每天提醒一次,仅限近 7 天内有过事件的看板(实现时同样用于 Review / Retro
  提醒,避免长期闲置的看板被持续提醒;Facilitator 自己的 `escalated` 事件不算活动)。
- [x] 看板级提醒的去重状态单独存表,不属于领域记录,不进备份。

**验收**:开启 Facilitator 并运行 `sync --watch --all-boards`;某 Agent 停在审批界面 10 分钟后收到
一条 Escalation 且不重复;`item block --reason` 4 小时后收到 Escalation;到 `standup_at` 收到站会摘要;
冲刺关闭次日未执行 `sprint review` 时收到提醒,执行后提醒停止。

**第二批**:回顾草稿已在 M14 完成,WIP 老化督促由 `[facilitator] aging_after_hours` 提供(默认 48 小时,
0 关闭,见 [Facilitator 与通知](facilitator-and-notifications.zh-CN.md#facilitator推动者)),Refinement 督促由
`[facilitator] refine_below` 提供(默认 3,0 关闭,同上)。

### M13:Agent 闭环(一)——可靠的启动与合并

**目标**:在任何看板上都能放心地启动和合并工作项。

2026-12-26 分析真实配置时发现两个会污染 Base Branch 的问题,M13 先修它们:worktree 从主检出的当前
HEAD 切出,却合并进 `base_branch`,两者不同时会带入无关提交;Finalizer 先合并、后测试,测试失败时
合并已经留在 Base Branch 上。

- [x] **真实看板保护**:调试构建没有设置 `HERDR_PLUGIN_STATE_DIR` 时拒绝打开数据库。
- [x] **看板级设置**:`[boards.<slug>]` 可以覆盖 `worktree`、`review`、`finalize`(按字段合并)和
  `workspace_mode`。`base_branch` 移到新的 `[worktree]` 一节,`[finalize] base_branch` 保留为别名。
- [x] **固定的 Base Branch**:启动时按「看板配置、全局配置、当前分支」的顺序确定,并记录在工作项上;
  worktree 从它切出,Finalizer 合并回它,之后修改配置不影响已经启动的工作项。
- [x] **测试通过后才推进**:在工作项自己的 worktree 里合并并测试,通过后才推进 Base Branch。主检出只在
  正好停在 Base Branch 上时快进一次;会覆盖未提交的改动时放弃推进,工作项留在 Review。
  Finalizer 把 Base Branch 合入工作项分支并测试,`finish` 再合并回去;期间 Base Branch 有新提交就重来。
- [x] **Completion Report**:Agent 用命令报告完工并附上总结,受阻时用 `item block --reason`。没有报告就
  停下的工作项仍进入 Review,但会标明没有报告:停下可能只是在提问。
- [x] **worktree 准备**:启动 Agent 之前,按 `.worktreeinclude` 复制被 Git 忽略的文件,再运行
  `[worktree] setup`。失败就不启动,工作项留在 Ready。

**验收**:主检出停在领先 `main` 的功能分支上时,启动并合并一个工作项,`main` 只增加它的提交;让合并后的
测试失败,`main` 不变;在有 `node_modules` 和 `.env` 的仓库里启动,Agent 不需要自己安装依赖。

### M14:Agent 闭环(二)——Automatic Review 与通知

**目标**:退回的工作项自动返工,只在轮到人时通知。自动化的边界见
[ADR 0002](adr/0002-automation-between-start-and-acceptance.md):启动始终由人决定,接受默认由人决定。

- [x] **Rework**:一个操作完成状态变更、发送原因和记录历史,由 Automatic Review 或人触发。原 Agent 还在时
  发给它,不在时在同一个 worktree 里启动新 Agent。
- [x] **逐条验收**:验收标准里每个列表项算一条,Reviewer 逐条给结论;有一条不满足就不能通过。
- [x] **查看 diff**:TUI 在 Herdr 面板里运行可配置的外部命令,不自带 diff 查看器。
- [x] **跳转**:`f` 跳到正在处理工作项的 Agent(Developer Agent、Reviewer 或 Finalizer);Agent 已退出时
  跳到它的 tab、工作区或 worktree。
- [x] **Automatic Review**(默认关闭):明确移到 Review 后先跑 DoD 检查,再请 Reviewer;退回就自动 Rework,
  最多 2 轮,人手动退回后重新计数。Rework 后没有新提交,或 Reviewer 没给结论就退出时,停下并通知人。
- [x] **自动接受**(默认关闭,2026-12-27 决定):`auto_done` 与 `auto` 同时打开时,审核通过后自动走完接受与合并,
  见 [ADR 0003](adr/0003-an-approval-can-accept-and-merge.md)。只接受审核过的提交,推送仍由人来做。
  不改代码就无法合并时自动退回 Rework,与审核退回共用次数;其他合并失败仍由人处理。
- [x] **即时同步**:用 Herdr 的 `pane.agent_status_changed` 事件钩子,看板关着时也能更新状态。
  关闭正在工作的 Agent 的窗格不触发这个事件,由下一次同步处理。
- [x] **后台定时任务**:`watch install` 安装 launchd / systemd 定时任务,每分钟同步一次并运行 Facilitator。
  不用常驻进程,因为插件更新不会重启旧进程。
- [x] **只在轮到人时通知**:审核通过等待接受、Agent 受阻或没有报告就停下、Rework 到上限、合并失败(自动退回的除外)、
  Agent(包括 Reviewer 与 Finalizer)Waiting for Approval 过久。同一件事只通知一次,由先抢占到这条
  工作项事件的进程发出。冲刺超期由 Facilitator 每天通知一次,直到冲刺被关闭或取消(2026-12-26 商定)。
- [x] **升级前备份**(来自 M13 的 Retro):升级数据库结构之前先备份,备份失败就不升级。
- [x] **整理 Review 与 Retro**:关闭冲刺后看板询问是否整理;Retro 可以由规划后端起草,人修改并挑选行动项
  (见 [ADR 0001](adr/0001-facilitator-never-decides.md))。

**验收**:一个工作项被 Reviewer 退回后自动返工并再次审核,人只收到「等待接受」一条通知;连续退回 2 轮后停在
Review 并通知人;看板关着时,Agent 停在审批提示上 10 分钟仍会收到 Escalation。

#### M13 与 M14 的接口

配置发布后再改名会影响已有用户,因此先定下名称:

```toml
[worktree]
base_branch = "main"            # 从 [finalize] 移来,旧写法仍然有效
setup = "pnpm install"          # 每次启动 Agent 前运行
setup_timeout_secs = 600        # 默认 600;也限制复制文件的时间

[review]
auto = true                     # 默认 false
max_rework = 2                  # 默认 2

[ui]
diff_command = "git diff {base}...{branch}"   # 默认值

[boards.my-repo.worktree]       # 只覆盖这个看板
base_branch = "develop"
```

- 完工报告:`item move S-12 review --summary "..."` 或 `--summary-file -`
- 返工:`item rework S-12 --from-file -`,TUI 按 `w`
- 查看 diff:TUI 按 `D`
- 跳转:`item focus S-12`,TUI 按 `f`
- Retro:`retro write --draft`,TUI 按 `T`
- 后台任务:`watch install`、`watch uninstall`、`watch status`

### M15:看得清的看板

**目标**:看板看得清,不误触、不误导,一眼知道哪些工作项轮到我。

- [x] **轮到我的工作项**:标题栏显示数量,`y` 跳到下一项;`o` 列出所有看板及各自的进展,并能直接切换。
- [x] **卡片与列**:标题最多两行,显示当前这一步持续了多久;长列按整张卡片滚动,记住各列选中的位置;
  Done 列把最近完成的放在最上面;窄窗口里仍显示完整的编号和数量。
- [x] **冲刺进度**:标题栏显示完成了多少点、还剩几天;燃尽图和累积流图重画。
- [x] **不误触**:粘贴的文字不触发快捷键,`Esc` 不丢掉已输入的内容,编辑器里写好的内容出错时也会保留。
- [x] **按键提示**:页脚和弹窗只显示当时可用的键,帮助显示实际绑定的键,空的看板说明怎样开始。
- [x] **中文界面与浅色终端**:固定文字和状态消息都有中文,默认主题跟随终端背景。
- [x] **遗留事项**:Reviewer 和 Agent 留下的建议与限制有清单,由人转为工作项或标记为不处理。
- [x] **在看板上完成更多操作**:取消进行中的审核或合并、设置依赖、把多项一起加入冲刺。
- [x] **多个仓库与多个 Herdr 会话**:同名仓库各有自己的看板,不关闭另一个会话里的标签页和工作区。
- [x] **更快**:审核和合并不重复运行已经通过的检查,测试套件也更快。
- [x] **一次只合并一项**:同一看板上接受的工作项排队合并,不再因为别的工作项先合并完而重新测试,
  见 [ADR 0003](adr/0003-an-approval-can-accept-and-merge.md)。
- [x] **排队启动**:人选好要做哪些,依赖完成、有空位时自动启动,
  见 [ADR 0004](adr/0004-queued-items-start-by-themselves.md)。
- [x] **测试稳定**:机器很忙时测试也能通过。
- [x] **文档**(S-74):README 只留要点,其余分到 `docs/` 下的几页,链接由测试检查。

### M16:多台机器(一)——派给指定的机器

**目标**:在常开的主机上说出需求,由 Agent 拆成工作项并分配机器,人确认一次后自动派出;每台机器都看到
同一块看板,做完的代码自动取回并合并。
边界见 [ADR 0005](adr/0005-machines-share-a-board-through-a-hub.md):看板只在主机上改变,启动仍由人决定,
审核与合并仍在主机上。同步服务是单独的项目 herdr-scrum-hub,两边的约定是那里的 `docs/protocol.md`。

- [x] **看得出是哪台机器**:工作项可以分配给一台机器,卡片、详情、列表、过滤和泳道都显示出来。
- [x] **同步服务**:登记机器,保存看板副本,转交消息和文件;在常开的机器上用 Docker 运行。
- [x] **连接**:一串连接码把一台机器接到同步服务;连接断了自己恢复,插件更新后换成新程序。
- [x] **同一块看板**:选定的看板共享出去,其他机器打开的看板几秒内跟着变,只读。
- [x] **派发**:`item start S-12 --on mini`;对方建 worktree、启动 Agent,用的是主机上最新的 Base Branch。
  一次派几项时同时启动,各有自己的 worktree,和在主机上一样。
- [x] **取回**:Agent 的状态、阻塞和 Completion Report 回到主机,提交随报告一起回来,之后按现有流程审核和合并。
- [x] **返工与收尾**:Rework 和消息交回原来那台机器;工作项可以收回;合并后每台机器的 `main` 都更新。
- [x] **排队派发**:Start Queue 也收分配给其他机器的工作项,依赖完成、那台机器有空位时自动派出;每台机器有自己的
  上限。Agent Skill 说明怎样拆分、分配,并在确认一次之后全部排队。

**验收**:两台机器各做三个工作项,一次排好队。每台机器上两个同时进行,第三个依赖另一台机器上的工作项,
等它合并后自动派出;其中一个被退回一次。全部合并后,三台机器的 `main` 是同一个提交;
期间断开一台机器的网络几分钟,它的工作项状态不变,恢复后报告照常到达;主机上没有共享的看板行为不变。

同一个冲刺里还做了原本留给下一步的几件事:

- [x] **由队列选机器**:没有指定机器的工作项按优先级分给有空位的机器;工作项可以标明难易程度,机器可以只接受
  一定难度以内的。
- [x] **换机器接着做**:做了一半的工作每隔几分钟存回主机;工作项收回、机器离开(`hub away`)或长时间离线(需要设置)后,
  在别的机器上从存下的进度继续。

### M17:一眼看懂的卡片

**目标**:看一眼卡片就知道是什么类型、多急、哪种 Agent 在做、做到哪里、改了多少。

- [x] **卡片**:类型、优先级颜色、难度、Agent 图标、改动行数和总耗时;Review 的卡片先写明现在在等什么。
- [x] **进度**:Agent 用 `item steps` 报告做到第几步,卡片上有进度条,其他机器上的工作项也有。
- [x] **展开一列**:`z` 或双击把一列展开,卡片显示更多内容;工作项换列时卡片滑过去。
- [x] **等人时进入 Blocked**:Agent 等人授权或回答时,Review 里的工作项也显示在 Blocked,
  见 [ADR 0006](adr/0006-a-wait-in-review-changes-the-column-only.md)。
- [x] **校验与合并排队**:`[dod] max_running` 限制同时运行的校验;`[finalize] prepare_ahead` 提前准备合并队列的下一项。
- [x] **备用的 Reviewer**:Codex 额度快用完时换成 `[review] fallback_agent`,恢复后换回。
- [x] **主干跟得上**:旧版 Git(2.30 起)也能同步;中途被中断时能恢复,`hub status` 说明没跟上的原因。

### M18:不留下还在运行的程序

**目标**:Agent 停下后不留下还在运行的程序,审核不再被误判为停下,测试跑得更快。

- [x] **一起结束**:看板结束 Agent 时,它在后台启动的程序也结束;离开共享看板前先停下旧的 Agent。
- [x] **等测试不算停下**:Reviewer 等自己放到后台的测试时,不再被当成没有结论就退出。
- [x] **退回的标记**:被退回的工作项在卡片上有标记,详情里最先看到原因。
- [x] **`q` 一次退一层**:先关弹窗、恢复全部列,最后才退出看板。

### M19:更少的 token

**目标**:每个工作项用更少的 token。交付后的实际用量还没有重新测量。

- [x] **启动参数**:`[extra_agent_args.<kind>]` 按难度和角色设置 Agent 的参数,例如简单的项用较低的推理强度。
- [x] **找得到该改的地方**:`scripts/modules.sh` 列出每个模块的用途,Agent 不用通读代码。
- [x] **任务说明**:各种任务说明和 Agent Skill 里,同一条规则只说一遍。
- [x] **校验更省**:`item check` 遇到没通过的就停;合并后只跑和工作项有关的测试。

### M20:可靠的数据

**目标**:看板不再悄悄写错或丢掉数据,并以 `0.4.0` 发布。

- [x] **不还原别人的改动**:编辑器保存和 `item refine` 只写自己改过的内容。
- [x] **完整的备份**:备份带上燃尽图和范围变更,不会留下写坏的文件。
- [x] **改过的验收标准**:历史和审核说明里看得到之前的内容,以及是谁改的。
- [x] **合并中断后能接着完成**:工作项不会没有合并就变成 Done。
- [x] **检查外来的标识**:同步服务和备份带来的看板标识与工作项编号不合规格时拒绝。
- [x] **机器的别名**:`[machines.NAME] alias` 让看板显示人起的名字。
- [x] **发布 `0.4.0`**:2027-01-01 已发布。

`0.4.0` 之后完成的主要内容,属于 `0.5.0`:

- [x] **确认一次后推送**:`herdr-scrum push` 或看板上的 `>` 列出要推送的提交和工作项,人确认后才推送。
- [x] **机器的颜色**:`[machines.NAME] color` 设置颜色;别名和颜色都可以在看板上或用 `hub machine` 设置。
- [x] **计划里写依赖**:冲刺计划用 `id` 和 `depends_on` 写明哪一项等哪一项。
- [x] **时间花在哪里**:`report flow` 和看板上的 `Q` 按阶段和机器统计耗时,并给出每小时能合并几项。
- [x] **Facilitator 的两个新提醒**:工作项停留过久,以及能开始的 Ready 项太少。
- [x] **不动人自己的检出**:看板只合并、删除自己创建的 worktree,Agent 也不在人的检出里工作。
- [x] **读不了设置时先停下**:`config.toml` 有错时,后台的步骤等它改好,不按默认设置继续。
- [x] **只合并接受过的提交**:接受之后又有新提交的工作项留在 Review。
- [x] **发布 `0.5.0`**:2027-01-01 已发布。

`0.5.0` 之后完成的主要内容,已随 `0.6.0` 发布:

- [x] **在其他机器上修改看板**:`[machines.NAME] may_change` 让一台机器请主机修改看板,默认关闭;启动 Agent、推送和
  设置仍只能在主机上做,理由见 [ADR 0008](adr/0008-the-main-machine-changes-a-board-for-others.md)。
- [x] **看板里的多行输入框**:没有键盘也能写长文字、编辑工作项和写回顾笔记。
- [x] **点得到的提示和问题**:最后一行的提示可以点,每个问题都有按钮;撤销不了的操作,点击以后先问。
- [x] **窄窗口只显示放得下的列**:卡片的编号不再被截断,点 `‹` 和 `›` 到其他列。
- [x] **查看设置**:`herdr-scrum config list` 列出每个设置现在的值和来源,`config template` 打印配置模板。
- [x] **后台命令的等待时间**:`[agent_tests] max_mins` 设置看板等 Agent 的后台命令多久。
- [x] **合并提交里的额外改动**:没有冲突却改了的文件写进工作项的历史和详情。
- [x] **消息只给原来的 Agent**:名字或窗格被别的 Agent 占用时,消息和 Rework 不会发错。
- [x] **发布 `0.6.0`**:2027-01-02 已发布。

`0.6.0` 之后完成的主要内容,属于下一个版本:

- [x] **`⋯ More` 按钮**:窄窗口放不下全部提示时,最后一行的 `⋯ More` 列出此刻能做的全部操作,点其中一行就是那个键(S-416)。
- [x] **连续编辑不再误报冲突**:在另一台机器的看板上连续编辑同一项时,第二次从刚保存的内容开始,不再把它当成别人的修改(S-418)。

## 5. 技术债(重构计划)

2026-12-11 的代码审查已修复:closed sprint 中「孤儿」工作项(含 v15 修复迁移)、sprint close
未结束待处理审核、worktree 回退项的 tab/徽章处理、撤销绕过只读保护、DEFERRED 事务、
`move_item`/`move_items` 重复实现、冲刺长度上限(90 → 31 天)。下列各项为当时列出的技术债,现已全部完成:

- [x] **统一移动服务(M)** —— 「移动 + 依赖检查 + finalize 门禁 + WIP/未提交警告 + 徽章/tab 副作用」
  在 `commands/item.rs`、`commands/review.rs` 与 `tui/app.rs` 中实现了约 6 次,已出现漂移
  (例如 WIP 警告在 CLI 与 TUI 表现不同)。抽出 `service::moves::{move_one, move_many}`,
  返回 `MoveOutcome { items, warnings, finalize_started }`,两个前端只负责渲染。
  **这也是 M8 DoD 门禁的落点**,建议在 M8 之前完成。
- [x] **配置按操作加载一次(M)** —— `Config::load()` 有约 33 处调用,每次重新解析 TOML;
  TUI 的主题/键位启动时加载一次,而 WIP/finalize/workspace_mode 每次实时读取,语义不一致。
  改为每个操作(以及每次 reload)加载一次并向下传 `&Config`。
- [x] **TUI reload 成本(S–M)** —— 每次 reload 都通过 `events_for_board` 加载全部事件历史
  (包括 `agent_output` 大字段)。改为只加载所选工作项的事件,或做增量缓存。
- [x] **Agent 同步状态机移出 store(M)** —— `apply_agent_states` 在 SQLite 层用原始字符串
  (`"working"`/`"idle"`…)判断流转。抽出纯函数
  `domain::agent_sync_transition(&Item, AgentStatus, now)`,并在 `herdr/dto.rs` 中把状态解析为枚举。
- [x] **`start.rs` 目标创建去重(S)** —— `start_item` 与 `request_review` 的 Shared/PerItem
  分支几乎相同,与 `create_shared_tab` 重复;合并为一个 `create_target(mode, …)`。
- [x] **拆分 `handle_key`(M,机械)** —— `tui/app.rs` 中约 900 行,由约 30 个弹层分支组成。
  拆成 `key_<overlay>` 方法,并引入 `enum Modal` + `active_modal()`,让按键、`has_modal`
  与绘制共用同一优先级顺序;Ctrl-C 在顶部统一处理一次。
- [x] **事件类型枚举(S)** —— 事件 `kind` 是散落在约 20 处 SQL 中的字符串字面量。报表不依赖它
  (只用于展示),风险低;可在 M11 新增 `added_to_sprint` 等事件时一并引入 `EventKind`。
- [x] **「承诺点数」语义(设计)** —— `committed_points` 在关闭时按冲刺最终范围计算,包含冲刺中途
  加入的项,因此速率报告中的「完成率」并非相对 Sprint Planning 时的预测。与 M11「范围变更」一起设计。
  **已定**:`committed_points` 保持「最终范围」语义(兼容旧数据),另冻结 `scope_added_points` /
  `scope_removed_points`(冲刺第一天之后的变更);Sprint Planning 时的承诺 ≈ 最终范围 − 新增 + 移出。

## 6. 暂不规划

- **多人与角色权限**(PO / SM 账号体系):与「个人 + Agent」定位不符。若将来需要,先只加 `owner` 字段。
  多台机器(M16)不在此列:它们都属于同一个人,没有账号和角色。
- **发布 / 版本规划**:父子层级 + M9 的 sprint tag 基本够用,等有真实需求再设计。
- **多团队共享 DoD**:单人场景下以看板级 / 全局配置覆盖即可。

## 7. 后续建议

M8–M11、M12 第一批与技术债已随 `0.3.0` 发布,M13–M19 和 M20 的第一部分已随 `0.4.0` 发布,M20 的第二部分已随 `0.5.0`
发布,`0.5.0` 之后完成的已随 `0.6.0` 发布,`0.6.0` 之后完成的属于下一个版本。
从 M13 起,每个里程碑用一个冲刺,在 herdr-scrum 自己的看板上完成。接下来做什么由人决定,候选有:

- **多台机器的后续**(原来的 M17,其中「自动选机器」已在 M16 完成):
  - 合并后推送到 GitHub,推送前由人确认一次:`herdr-scrum push` 已完成(S-326),在看板上按 `>` 也可以
    (S-327)。不做自动推送,理由见 [ADR 0007](adr/0007-a-human-confirms-every-push.md)。
  - 网页看板:等人给出详细的设计后再做。
  - 在其他机器上也能修改看板,由主机执行:已完成(S-381、S-392、S-393),默认关闭。还不能从那里启动 Agent、
    给 Agent 发消息或开始审核,理由见 [ADR 0008](adr/0008-the-main-machine-changes-a-board-for-others.md)。
  - Reviewer 也在其他机器上运行。
  - Windows 不经过 WSL2 直接运行。
- 第 6 节的暂不规划项,有了真实需求再重新评估。
