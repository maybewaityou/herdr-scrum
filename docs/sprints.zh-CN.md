# 冲刺

[← README](../README.zh-CN.md) · [English](sprints.md) | **简体中文**

## 在看板上完成整个冲刺

看板可以不借助 CLI 完成整个冲刺循环:

- `S` 打开冲刺表单:天数、目标和 **start now / plan only** 模式。已有活跃冲刺时表单默认 plan only;在 `[ Start sprint ]` 或 `[ Schedule sprint ]` 上按 Enter 提交
- `E` 编辑活跃冲刺,或正在查看的计划冲刺(名称、天数、目标)
- `X` 请求确认后关闭冲刺(显示已完成点数、有多少未完成工作项返回 Backlog,以及多少项保持归档)
- `P` 在活跃冲刺与 Backlog 之间切换所选工作项;有标记的工作项时,[一起处理所有标记项](board.zh-CN.md#同时处理多个工作项)
- `a` 选择所选工作项的[依赖](commands.zh-CN.md#依赖)
- `V` 选择[看板显示什么](board.zh-CN.md#看板显示什么),例如过去的冲刺
- `G` 打开[冲刺规划器](#冲刺规划器)

## 冲刺规划器

`G` 打开一个全屏、多轮的需求对话。输入该冲刺要达成的目标;助手会提出澄清问题。当需求足够清晰时,按 `Ctrl+G`:助手会被要求输出一份严格的 JSON 计划,随后打开一个包含目标、时间盒和工作项的预览。底部的输入框在矮窗口里也始终保留正在输入的那一行和它的边框,上面的对话让出空间。

- `y` / Enter 开始冲刺,并在**同一个 SQLite 事务**中写入新工作项、复用的工作项、冲刺目标项以及需求文档的关联;任何一项写入失败时什么都不留下,规划器会说明原因,因此坏计划不会留下空冲刺
- `n` / Esc 返回对话继续完善
- `Ctrl+L` 清空整个对话并开始一个全新的无头会话
- Esc 关闭规划器但保留对话;`G` 可重新打开。还没发送的消息会被放弃,所以 Esc 会[先提示](board.zh-CN.md#在表单里按-esc)。接受计划时也会关闭规划器;还没发送的消息会保留为草稿,下次打开时仍在

当已有活跃冲刺时,规划器会拒绝生成;请先用 `X` 关闭。它不会启动 Herdr Agent:每一轮都会用所选的无头规划器运行对话、看板元数据、未进入冲刺的 Backlog,以及(在已安装时)所选工作流技能的内容,并禁用具备写入能力的工具。若计划中的工作项设置了 `existing_key`,接受预览时会把对应 Backlog 项移入新冲刺,而不是重复创建。规划器只会被提供未完成、未进入冲刺的工作项;计划如果复用了不存在或已完成、已取消的工作项,会在计划到达时就被拒绝。复用的工作项保留它在看板上的点数:预览显示这些点数并计入总数,如果计划里写了不同的点数,会说明计划里的点数不会生效。预览也会显示计划会给出的[警告](machines.zh-CN.md#哪些机器接新的工作项),例如复用的工作项改难度后超过了它那台机器的上限;接受后状态栏也会保留这条提醒。

### 需求工作流技能

规划器在一轮开始时,会检查是否安装了 [`mattpocock/skills`][matt-skills] 或 [`superpowers`][superpowers];若已安装,就把该技能集的需求工作流嵌入系统提示词中(`grilling` 中的访谈者、`to-spec` 中的规格模板,或 `brainstorming` 的设计对话)。两者都安装时,**Matt Pocock 的技能优先**。检测会查看 `~/.claude/skills`、`~/.agents/skills`,以及 `~/.claude/plugins/installed_plugins.json` 中列出的每个插件(遵循 `CLAUDE_CONFIG_DIR`)。

启用工作流后,最终 JSON 还会包含一个 `requirements` 字段:完整的需求文档(Markdown)。接受计划时,它会写入看板仓库中的 `docs/requirements/<sprint-name>.md`(若文件已存在,则追加 `-2`、`-3`、… 后缀)。文档在冲刺事务之前写入;若保存失败,为它新建且仍为空的目录会被删除,原来就有的目录不动,预览会保持打开,以便修复问题后重试;若随后写入看板失败,刚写入的文档会被删除,若 `docs/requirements` 或 `docs` 目录是这次创建的也会一并清理。文档先写入同目录的临时文件再改名,所以写到一半失败不会留下残缺文件;若保存进程在改名之前被杀,留下的临时文件会在下一次保存任何需求文档时、超过十分钟没人写之后被删除,其他文件和刚写的临时文件不动。每个后端都以禁用写入能力的方式运行(`pi`/`omp` 使用 `--no-tools`,Claude Code 使用 `--tools ""`,Codex 使用 `--sandbox read-only`);文档由本应用写入。

将 `skills` 设为 `"auto"`(默认)、`"mattpocock"`、`"superpowers"` 或 `"off"` 可覆盖检测:

```toml
[sprint_planner]
backend = "pi"      # pi | claude | codex | omp
timeout_secs = 180
skills = "auto"
```

### 规划后端

`backend` 选择内置预设;默认是 `pi` 的无头打印模式。规划器通过传入 `{session}`(小写 UUID v4)让后端保持多轮记忆,因此清空对话(`Ctrl+L`)会开始一个新的 UUID。

| 后端 | 命令 | 会话策略 |
| --- | --- | --- |
| `pi` | `pi -p` | `--session-id`(创建或打开) |
| `claude` | `claude -p` | 首轮使用 `--session-id`,之后使用 `--resume` |
| `codex` | `codex exec` | 首轮使用 `codex exec`,之后使用 `codex exec resume <id>` |
| `omp` | `omp -p` | `--session-id`(创建或打开) |

Claude Code 和 Codex 需要在插件状态目录下保存少量状态,以记住对话是否已开始;Codex 还需记住其线程 id。Oh My Pi 只接受小写 UUID 会话 id,因此规划器使用 UUID v4。所选 CLI 必须已安装并登录。这些预设分别用 pi 1.9.0、Claude Code 2.1.341、Codex CLI 0.175.0 和 Oh My Pi 19.4.10 测试过。

若要使用其他无头命令,请省略 `backend`,改为设置 `command`/`args`;`{session}`、`{system}` 和 `{cwd}` 会在 `args` 中展开,用户消息始终作为最后一个参数追加。两者同时存在时,`backend` 优先。

[matt-skills]: https://github.com/mattpocock/skills
[superpowers]: https://github.com/obra/superpowers

## 根据文件规划冲刺

`plan` 是 TUI 规划器面向 agent 的对应物。它复用同一套校验和同一个单事务创建逻辑,但计划来自 JSON 文件而不是对话:

```json
{
  "goal": "交付该功能",
  "days": 14,
  "items": [
    {
      "title": "实现 API",
      "kind": "story",
      "priority": 1,
      "points": 3,
      "difficulty": "medium",
      "labels": ["api"],
      "description": "要做什么",
      "acceptance": "- 如何验证\n- 每条标准一个列表项",
      "existing_key": null,
      "id": "api",
      "depends_on": []
    }
  ]
}
```

- `--from <FILE|->` 读取计划;`-` 表示 stdin。
- `--doc <FILE>` 附加 Markdown 需求文档,保存到 `docs/requirements/<冲刺名>.md`。也可以改用计划里的 `requirements` 字段;两者同时提供会报错。路径会写入冲刺,`requirements list` 会标记为 `linked`。
- `--mode new`(默认)创建新冲刺;`--mode append` 把计划追加到活跃冲刺,不会新建冲刺。
- 设置 `"existing_key": "S-3"` 可把已有的 Backlog 工作项拉进冲刺,而不是重复创建。未知 key 会中止整个计划;Done 与 Cancelled 项不可复用。复用的工作项保留它在看板上的点数,计划里的 `"points"` 不会改变它。`--json` 按 `item show --json` 的方式输出新建和复用项,所以在 Review 里[等待](working-with-agents.zh-CN.md#agent-在-review-里等你)的复用项显示为 `blocked` 并带有 `waiting`。
- `"id"` 给工作项一个只在这份计划里有效的短名称,`"depends_on"` 列出它要等的工作项:计划里的 `"id"`,或看板上已有工作项的编号,例如 `["csv", "S-20"]`。用 `"existing_key"` 引用的工作项也可以写它的编号。重复的 `"id"`、找不到的名称、依赖自己或成环都会拒绝整份计划,报错会写明是哪一项。
- 依赖和工作项在同一个事务里写入,所以其中任何一项有错时什么都不写。用 `"existing_key"` 引用的工作项保留原有的依赖,只增加新的依赖。没有这两个字段的计划,行为和输出不变。
- 设置 `"machine": "mini"` 可把工作项分配给一台[机器](commands.zh-CN.md#机器),复用的工作项也可以。不写时,新工作项没有机器,复用的保持原来的分配。
- `"kind"` 是 `--kind` 接受的[类型](commands.zh-CN.md#类型)之一,不写就是 `task`。
- `"difficulty"` 是 `easy`、`medium` 或 `hard`,见[难度](commands.zh-CN.md#难度)。复用的工作项不写时保持原来的难度,写 `"none"` 则清除。如果计划改动了复用工作项的难度,使它超过了它那台机器的[上限](machines.zh-CN.md#哪些机器接新的工作项),修改照样保存;预览、实际执行和 `--json` 的 `warnings` 都会提醒。
- `--dry-run` 只校验并打印预览,包括哪些项会被复用以及每项等待什么。复用的工作项显示它在看板上的点数,也按这个点数计入总数;如果计划里写了不同的 `"points"`,这些点数不会生效,会以 `ignored_points` 显示并给出警告。它会像实际执行一样检查冲刺名称:去掉首尾空白后不能为空,也不能与其他冲刺重名;复用不存在、已完成或已取消的工作项时也会拒绝,与看板上的规划器预览和实际执行一致。
- 试运行的文字和 `--json`、看板上的计划预览都会显示每项的 `"id"` 和依赖。应用后的 `--json` 会在等待其他工作项的工作项上加上解析为编号的 `depends_on`。
- 不带 `--dry-run` 时,先写需求文档,再在同一个 SQLite 事务中写入冲刺、其全部工作项、这些工作项的依赖、冲刺目标项和文档关联。若需求文档保存失败,不会向看板写入任何内容,为它新建且仍为空的目录会被删除,原来就有的目录不动;若写入看板失败,什么都不留下,刚写入的文档也会被删除,若是这次创建的 `docs/requirements` 和 `docs` 目录也一并清理。new 模式会拒绝已有活跃冲刺;append 模式要求存在活跃冲刺。
- `--name` 默认 `sprint-YYYY-MM-DD`;`--days` 覆盖计划中的 `days`(append 模式不接受 `--name`/`--days`)。冲刺名称会去掉首尾空白，不能为空，也不能和其他冲刺重名，无论用哪种方式开始、计划或编辑冲刺。

## 产品目标(Product Goal)

每个看板可以有一个生效中的产品目标,作为 Backlog 排序的长期方向:

```bash
herdr-scrum boards goal set "最快地审阅 Agent 的工作"
herdr-scrum boards goal show            # 当前目标与历史(--json)
herdr-scrum boards goal achieve --note "v1 已发布"   # 或:abandon
```

只有在当前目标被标记为达成或放弃后才能设置新目标;目标内容不能为空。已结束的目标作为历史保留(也包含在备份中)。放得下时,TUI 标题栏显示当前目标(`◆`);冲刺规划器会被要求服务于它,`sprint review` 报告也会列出。

## 冲刺目标(Sprint Goal)

用 `item new --goal-item` 或 `item edit KEY --goal-item` / `--no-goal-item` 标记直接服务于冲刺目标的工作项(规划器的 JSON 计划支持同名字段 `goal_item`),卡片上显示 `◎`。

- `standup` 以「Sprint Goal progress」开头:目标项完成数 / 总数,以及未完成的目标项(阻塞的排在最前)。
- `sprint close --goal-met yes|partial|no [--goal-note "..."]` 记录目标达成情况。TUI 的 `X` 对话框会根据目标项进度预填,按 `g` 切换。关闭时会把目标项进度冻结在冲刺上(未完成项回到 Backlog 之前)。
- `report velocity` 增加「Goal」列与目标达成率;`retro write` 写入目标达成结论与目标项进度。

## 就绪定义(Definition of Ready)与 Backlog 细化

```toml
[dor]
require_acceptance = true
require_points = true
# require_description = true
# require_dependencies_done = true   # 所有依赖已 Done、Cancelled 或归档
# max_points = 8                     # 更大的项必须先拆分
enforce = "warn"                     # off | warn(默认)| block
```

未配置时没有任何规则(`[boards.<slug>.dor]` 可按看板覆盖)。不满足规则的 Backlog/Ready 项在 TUI 卡片上显示 `⚠ not ready`,详情面板列出缺失项;`item show`(`--json` 中的 `"dor"`)会报告,`item list --not-ready` 可列出它们。Backlog → Ready 时按 `enforce` 警告或拒绝;在 CLI 中可用 `--force` 绕过并记录 `dor_bypassed` 事件。

`item refine KEY` 调用冲刺规划器的无头后端(只读),补全验收标准、估点、判断[难度](commands.zh-CN.md#难度),并在工作项过大时给出拆分方案。它会先展示建议并在写入前询问(`--apply` 直接写入;`--json` 输出供审阅,加上 `--apply` 时其中的 `item` 与 `item show --json` 的输出相同)。问题写到 stderr,所以接上 `| tee proposal.txt` 时仍然可以回答;没有终端时不询问,也不写入。采纳后验收标准、点数与难度会替换原值,建议的描述只在原描述为空时填入,拆出的子项以该项为 `parent` 创建在 Backlog 中。其余内容以看板上的为准,规划器工作期间的改动也会保留。如果这期间验收标准、点数或难度被改过,而建议会替换它们,就会拒绝写入并写明是哪些;再运行一次 `item refine`,会按现在的内容细化。建议要么全部写入,要么完全不写。`--from FILE` 可直接应用手写的细化 JSON,不调用规划器;`item refine --json` 打印的文件可以原样传入,没有任何建议的细化会被拒绝。

`item estimate KEY [--runs 3]` 让多个相互独立的规划器会话给出斐波那契估点,展示每个结果、范围与中位数,并在分歧超过一个台阶时提示。它从不写入点数;由你用 `item edit KEY --points N` 决定。

## 时间盒、范围与流动

- **关闭**:`sprint close` 会把未完成的冲刺工作项返回 Backlog,并记录速率。已归档的未完成项保持归档(保留原冲刺与状态),并在关闭摘要中单独报告,不会被重新打开。在另一台机器上的工作项会被[收回](machines.zh-CN.md#收回工作项),取消冲刺时也一样。
- **取消冲刺**:`sprint cancel --reason "..."` 在冲刺目标失效时提前结束当前冲刺。未完成项回到 Backlog(记录 `sprint_cancelled` 事件),已完成项保留在该冲刺中;被取消的冲刺不记录速率,预测与 `report velocity` 都会忽略它。已关闭或已取消的冲刺不能编辑;`sprint edit` 会说明它处在哪种状态。
- **范围变更**:加入或移出冲刺会记录 `added_to_sprint` / `removed_from_sprint` 事件。关闭冲刺时会按本地日期冻结第一天之后新增或移出的点数(`scope_added_points`、`scope_removed_points`);已关闭的冲刺保留当时记下的数字。`sprint close` 会打印它们,`report velocity` 在 *Committed*(最终范围)旁增加 *Scope change* 列。燃尽报告增加范围列与燃起图(`report burndown`;TUI 的 `B` 图表增加范围线),避免把新增工作误读为交付变慢。
- **时间盒**:超过结束日期的活跃冲刺会在 TUI 标题栏(`已超期 N 天 · 按 X 关闭`)与 `sync` 中提示(`sync --watch` 每小时重复一次;后台定时任务写入它的日志)。[Facilitator](facilitator-and-notifications.zh-CN.md#facilitator推动者) 每天通知你一次。配置

  ```toml
  [sprint]
  auto_close = true      # 由 sync / TUI 自动关闭超期冲刺
  # forecast_sprints = 3 # 预测时平均的已关闭冲刺数
  ```

  后会直接自动关闭超期冲刺。
- **预测**:`sprint start` 会打印最近已关闭冲刺的平均速率并建议作为容量(`--json` → `forecast`);冲刺规划器也会按此规模给出计划。

## 容量与 WIP 上限

`sprint start`、`sprint schedule` 与 `sprint edit` 支持 `--capacity N`(故事点);`sprint edit --clear-capacity` 可清除。容量会显示在 `sprint current` 中,但不会阻断任何操作。WIP 上限通过 `[wip_limits]` 配置;超过时 `item move`、不加 `--queue` 的 `item start`、`item unblock` 与 TUI 状态栏会给出警告,但**不会阻止**这些操作。归档项不计入。提醒、看板与[启动队列](working-with-agents.zh-CN.md#排队启动)都用同一种数法,见下文。只有启动队列会遵守 `in_progress`:它所在机器上的数量少于上限时才启动下一项。

```toml
[wip_limits]
in_progress = 4
review = 5

[wip_limits.machines]
mini = 2
```

- `in_progress` 是一块看板在你的每台[机器](commands.zh-CN.md#机器)上最多几项在途工作,因为 Agent 只有在同一台电脑上才会互相拖慢。`[wip_limits.machines]` 给一台机器单独的数字,也可以写这台电脑在[同步服务](machines.zh-CN.md)上的名字。
- 本机和其他机器都用同一种数法:一台机器上 In Progress 的工作项,加上马上会进入 In Progress 的。对这台电脑来说,后者是启动队列正在启动 Agent 的工作项;对其他机器来说,是已经派出、还没开始的工作项。
- 没有分配的工作项和分配给这台电脑的,都算在这台电脑上。没有连接同步服务时,这台电脑没有名字,所以分配给哪台机器就算在哪台机器上。没有工作项分配给其他机器时,这个上限就是整块看板的上限。
- 移动时的警告只看被移动的工作项所在的机器。状态栏列出每台超出的机器,其他机器会写出名字:`超过 WIP 上限：进行中 mini 3/2`。
- 不加 `--queue` 的 `item start` 与 `item unblock` 只看被启动或解除阻塞的工作项所在的机器;一次操作几项时,每台机器只警告一次;看板上按 `s` 启动和按 `u` 解除阻塞后也同样显示。数里确实包含还没开始的工作项时,提醒会写明:其他机器是 `mini has 2 item(s) In Progress or on their way; the WIP limit there is 1`(`mini` 上有 2 个工作项在进行中或已派出;那里的 WIP 上限是 1),本机是 `In Progress has 2 item(s), including those still starting; the WIP limit is 1`(“进行中”有 2 个工作项,其中有的还在启动;WIP 上限是 1)。`--queue` 本来就遵守上限,不会警告。派给这台电脑的工作项,其 Agent 在这里运行 `item unblock` 时不警告:名额由主机管理。
- `review` 按整块看板计算,因为所有工作项都在这台电脑上审核。

## Sprint Review 与回顾

TUI 开着时,冲刺一关闭(包括由 CLI 或自动关闭),看板就会询问是否现在整理 Sprint Review;写完后再询问是否接着整理回顾。两步都可以跳过,之后随时按 `I` 和 `T` 打开。它们针对正在查看的冲刺(`V`),否则针对活跃冲刺或最近关闭的冲刺。

### Sprint Review

`sprint review [--sprint NAME]` 把冲刺的增量汇总到 `docs/review/<sprint>.md`(`--out PATH`,或 `--print` 输出到标准输出;已有文件除非 `--force` 否则保留)。只有满足完成定义的 Done 项才属于增量;DoD 未通过或被 `--force` 跳过门禁的 Done 项单独列在 *Not in the Increment* 中。每一项会显示合并的分支以及 finalize 门禁记录的 base 分支 commit。未完成的工作项与反馈会显示它在看板[所在列](working-with-agents.zh-CN.md#agent-在-review-里等你)的状态:有 Agent 在 Review 里等待时是 Blocked。`--feedback "..."`(可重复)把每条反馈变成一个 Product Backlog 故事(`external_ref = review:<sprint>`,标签 `feedback`)。*Follow-ups* 一节列出这个冲刺的工作项上你还没有[处理](review-and-merge.zh-CN.md#遗留事项follow-up)的遗留事项。TUI 中按 `I` 打开同样的评审视图,`a` 添加反馈,`w` 写入文档(已有文档时先询问)。文档与它加入 Product Backlog 的反馈要么一起生效,要么都不生效:整份文档先写入临时文件,再把看板改动提交,最后只剩改名为正式文件;文档写不成时,两边都和以前一样,旧文档保持不变,再次写入也不会重复加入相同的反馈。若最后改名失败且看板改动也无法撤回,命令和看板会说明两个原因以及看板上留下了什么。长消息会在弹窗中换行并随文档一起滚动,可以完整查看,输入反馈时也能用 PageUp/PageDown 滚动;出现新消息时弹窗会回到顶部,确保提示可见。添加反馈后若无法重建评审,看板会同时显示反馈是否已保存(或没保存的原因)以及重建失败的原因。配置

```toml
[sprint_review]
tag = true             # 关闭冲刺时给 base 分支打 tag
# tag_prefix = "sprint/"
```

后,关闭冲刺会在 base 分支(`[worktree] base_branch`,否则为当前分支)上打 `sprint/<name>` tag,作为增量锚点。

### 回顾

`retro write` 把回顾写入 `docs/retro/<冲刺名>.md`(或用 `--out`)。开头是看板记录的数据:日期、目标、容量、承诺点数、速率、关闭时剩余点数、已完成和退回 Backlog 的工作项、每次退回返工(Rework)与阻塞(Impediment)及其原因,以及各阶段耗时。被取消的冲刺不记录速率,因此它的回顾没有 Velocity 这一行。"What went well / What to improve / Action items"小节留给你的笔记。已有文件不会被覆盖,除非传 `--force`;在终端中可用 `--edit` 在[你的编辑器](board.zh-CN.md#使用编辑器)里打开。文档与它加入 Product Backlog 的所选行动项要么一起生效,要么都不生效:整份文档先写入临时文件,再把看板改动提交,最后只剩改名为正式文件;文档写不成时,两边都和以前一样,旧文档保持不变,再次写入也不会重复加入相同的行动项。若最后改名失败且看板改动也无法撤回,命令和看板会说明两个原因以及看板上留下了什么,你的笔记不会丢失。长消息会在弹窗中换行并随文档一起滚动,可以完整查看;出现新消息时弹窗会回到顶部,确保提示可见。

加上 `--draft`,规划后端(`[sprint_planner]`)会根据看板记录起草这些笔记,并在你的编辑器中打开,确认后才写入文档。标记为 `[x]` 的行动项会进入 Product Backlog,其余只列在文档中。如果你选择不写入,或者文档无法写入,笔记会保留下来,下次 `retro write --draft` 从这份笔记继续,不再请规划器重新起草。没有终端或使用 `--json` 时只输出草稿。`--from FILE`(`-` 表示标准输入)写入这种格式的笔记。

TUI 中按 `T` 可以做同样的事:`d` 在后台起草,`e` 在编辑器中打开笔记,`Tab` 和 `Space` 选择行动项,`w` 写入。草稿必须先经过编辑器,`w` 才会写入。文档已存在时,由你选择覆盖还是保留。

没有键盘也能写笔记:点 `e 编辑`,它们会在[多行输入框](board.zh-CN.md#多行输入框)里打开,在里面也用 `[x]` 标记行动项。点一下某个小节的 `-` 后面就可以输入。草稿还没有编辑过时,点 `w 写入` 会先打开输入框;觉得草稿不用改,直接点 `[ 完成 ]` 就行。你写的时候送到的草稿,等输入框或编辑器关闭后再加进来。草稿一送到就会保存,所以看板在这之前结束也不会丢:再打开时,你的笔记里已经有它。

尚未写入的笔记再按 `T` 就会回来,看板结束以后也一样,即使是突然结束。它们一直保留到 `w` 写入文档为止,选择保留已有的文档以后也一样。要回到文档里的内容,按 `x` 或者点 `[ 放弃笔记 ]`,只要还有没写入的笔记就有这个按钮。它会先问一次,然后显示文档里的笔记;还没有文档时,笔记就是空的。把笔记全部删掉,下次按 `T` 时也是这样。

回顾行动项是可跟踪的工作,而不是文档里的勾选框。`retro add-action [--sprint NAME] "..."` 会在 Product Backlog 中创建一个 `improvement` 类型的工作项(默认优先级 2,`external_ref = retro:<sprint>`);`retro actions` 列出未完成的行动项(`--all` 包含已完成的)。`retro write` 会先列出往期回顾中仍未完成的行动项,并在 *Action items* 中列出本冲刺的行动项;它们会显示看板[所在列](working-with-agents.zh-CN.md#agent-在-review-里等你)的状态。冲刺规划器能看到未完成的改进项,并建议至少纳入一项到新冲刺。`improvement` 也是 `item new --kind` 可以用的[类型](commands.zh-CN.md#类型)。
