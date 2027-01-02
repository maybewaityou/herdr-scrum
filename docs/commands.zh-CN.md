# 命令

[← README](../README.zh-CN.md) · [English](commands.md) | **简体中文**

## 选择看板

全局参数 `--board <slug|id>` 用于选择看板;省略时使用当前仓库的看板,首次使用时自动创建。`item list` 这类只读命令和 dry run 既不创建看板,也不创建数据库。

- 仓库按路径区分。两个文件夹都叫 `api` 时,先建的看板 slug 是 `api`,后一个是 `api-2`。名字里没有 ASCII 字母和数字(例如全是中文)时,slug 依次是 `default`、`default-2`……,看板名称仍显示文件夹名。`herdr-scrum boards` 会列出所有看板和各自的进展,[在看板上按 `o`](board.zh-CN.md#所有看板) 也可以。
- 仓库移动后,看板会跟过去,在新位置运行的第一个命令用一行提示说明;用 `--board` 或 `default_board` 选中该看板时也一样。它只认完全相同的文件夹名,所以改了名的文件夹会得到新看板。已归档的看板不会跟随。
- `boards` 和 `doctor` 会标出目录已不存在的看板。

在[配置](configuration.zh-CN.md)里设置 `default_board = "my-repo"` 后,不带 `--board` 的命令无论在哪里运行都使用这个看板。

## 命令示例

运行 `herdr-scrum --help` 查看完整命令列表。

即使没有人读完输出(例如 `herdr-scrum doctor | head -1`),命令也会照常做完,退出码只表示工作有没有做成。如果输出因为别的原因写不出去(例如磁盘已满),命令同样会做完,但随后会报错。

```bash
# 看板(按 ? 查看完整键位参考 · q 逐层后退 / 退出 · hjkl 导航 ·
#       y 轮到你 · o 所有看板 · n 新建 · s 启动 · f 跳转 · D 查看改动 · m 移动 · d 完成 · / 过滤 · r 重载)
herdr-scrum board
herdr-scrum --board demo board

# 工作项
herdr-scrum item new "Fix login timeout" --points 3
herdr-scrum item new "Make the sync safe to repeat" --points 5 --difficulty hard
herdr-scrum item new "Write spike notes" --kind spike --sprint backlog
herdr-scrum item new "Cache the build in CI" --kind infra
herdr-scrum item list
herdr-scrum item list --status review --json
herdr-scrum item show S-1
herdr-scrum item move S-1 ready
herdr-scrum item move S-1 in-progress
herdr-scrum item move S-1 review
herdr-scrum item move S-1 review --summary "加了重试;测试通过"   # Completion Report
herdr-scrum item move S-1 review --summary-file -   # 从标准输入读取总结
herdr-scrum item move S-1 review --summary "..." --follow-up "超过 1 GB 的上传很慢"
herdr-scrum item steps S-1 2/5          # Agent 做到了第几步(见 working-with-agents.zh-CN.md)
herdr-scrum item check S-1              # 运行完成定义的校验(In Progress 或 Review)
herdr-scrum item test S-1 -- ./measure.sh   # Agent 在等这条命令(见 working-with-agents.zh-CN.md)
herdr-scrum item move S-1 done
herdr-scrum item block S-1 --reason "need API key"
herdr-scrum item unblock S-1

# 独立 Agent 审核(由人发起;见 review-and-merge.zh-CN.md)
herdr-scrum item review start S-1 --agent claude
herdr-scrum item review show S-1
# 审核 Agent 使用任务简报中的 token 回写结论:
herdr-scrum item review finish S-1 --verdict approved --note "tests pass" \
  --criteria-json '[{"index":1,"met":true,"note":"手动测过"}]' --token <token>
herdr-scrum item review cancel S-1

# 遗留事项:Agent 留待以后处理的内容(见 review-and-merge.zh-CN.md)
herdr-scrum follow-up list              # --all 包含已处理的
herdr-scrum follow-up file 3            # 转为 Product Backlog 里的工作项
herdr-scrum follow-up dismiss 4

# Review → Done 收尾(配置 [finalize] 时)
herdr-scrum item move S-1 done          # 启动收尾 Agent,工作项仍在 Review
herdr-scrum item move S-2 done          # S-1 正在合并,它在合并队列里等候
herdr-scrum item finalize show S-2      # 前面还有几项
herdr-scrum item finalize cancel S-2    # 取消排队,或取消正在进行的合并
herdr-scrum item move S-1 done --force  # 跳过合并/清理,立即接受

# 依赖:S-2 等待 S-1
herdr-scrum item depend S-2 --on S-1
herdr-scrum item undepend S-2 --on S-1
herdr-scrum item list --ready            # 可以着手做的 Ready 项
herdr-scrum item move S-2 in-progress --force   # 绕过依赖检查

# 批量移动(单事务)与同一优先级组内的手动排序
herdr-scrum item move --to ready --key S-1 --key S-2
herdr-scrum item rank S-2 --top
herdr-scrum item rank S-2 --after S-1

# 过滤:类型、标签(可重复)、优先级、难度、全文、数量上限
herdr-scrum item list --kind bug --label api --priority 2 --text timeout --limit 20
herdr-scrum item list --difficulty easy
herdr-scrum item list --overdue

# 把工作项分配给其他机器(名称:小写字母、数字、连字符)
herdr-scrum item new "Build the installer" --machine mini
herdr-scrum item edit S-1 --machine mini
herdr-scrum item edit S-1 --clear-machine
herdr-scrum item list --machine mini
herdr-scrum item start S-1 --on mini   # 在那里启动它的 Agent(见 machines.zh-CN.md)
herdr-scrum item take-back S-1   # 从正在做它的机器上收回

# 通过同步服务把几台电脑连在一起(见 machines.zh-CN.md)
herdr-scrum hub connect -          # 粘贴连接码
herdr-scrum hub status             # 哪些机器在线
herdr-scrum hub invite mini        # 给另一台电脑的连接码
herdr-scrum hub revoke mini
herdr-scrum hub disconnect
herdr-scrum boards share           # 让其他电脑看到这块看板
herdr-scrum boards unshare
herdr-scrum boards join            # 在另一台电脑的克隆里:在那里显示这块看板
herdr-scrum boards leave

# 截止日与时间跟踪(日期 YYYY-MM-DD,时间以分钟计)
herdr-scrum item new "Ship it" --due 2027-01-15 --estimate 90 --spent 30
herdr-scrum item edit S-1 --due 2027-02-01 --estimate 120
herdr-scrum item edit S-1 --clear-due --clear-estimate --clear-spent

# 复制或移动到另一个看板
herdr-scrum item transfer S-1 --to-board other-project --copy
herdr-scrum item transfer S-1 --to-board other-project

# 软归档:隐藏工作项但保留历史
herdr-scrum item archive S-1
herdr-scrum item unarchive S-1
herdr-scrum item list --include-archived

# 编辑字段;不带参数时打开你的编辑器
herdr-scrum item edit S-1 --title "New title" --points 5 --priority 1
herdr-scrum item edit S-1 --difficulty easy
herdr-scrum item edit S-1 --clear-difficulty
herdr-scrum item edit S-1 --external-ref github:owner/repo#123
herdr-scrum item edit S-1 --base-branch main
herdr-scrum item edit S-1 --clear-base-branch
herdr-scrum item edit S-1          # 打开你的编辑器

# 父子 / 子任务层级(任意工作项都可作为父项)
herdr-scrum item new "Add pagination" --parent S-3
herdr-scrum item edit S-4 --parent S-3
herdr-scrum item edit S-4 --clear-parent

# 将 Ready 工作项作为标签页 + Agent 启动(先试运行)
herdr-scrum item start S-1 --agent claude --dry-run
herdr-scrum item start S-1 --agent claude
# 同时启动多个工作项,每项一个 Agent
herdr-scrum item start S-1 S-2 S-3
# 能启动的马上启动,其余的等依赖完成、有空位时启动
herdr-scrum item start S-1 S-2 S-3 --queue
herdr-scrum item unqueue S-3            # 取消排队,它留在 Ready
# 原生的 Agent 参数写在 --agent-arg 后面(可以以 - 开头);多个参数重复写 --agent-arg
herdr-scrum item start S-1 --agent claude --agent-arg --dangerously-skip-permissions

# 把 Review 工作项退回返工(Rework):改状态、通知 Agent、写入历史一步完成
herdr-scrum item rework S-1 "重试逻辑没有测试。"
herdr-scrum item rework S-1 --from-file -   # 从标准输入读取原因

# 向工作项已关联的 Agent 发送后续消息
herdr-scrum item prompt S-1 "请为这个超时补一个回归测试。"
herdr-scrum item prompt S-1 --from-file review-notes.md
# 同时把 Agent 的最近终端输出记录为事件
herdr-scrum item prompt S-1 "跑完整测试。" --capture

# 在 Herdr 中跳到正在处理工作项的 Agent,或它的标签页、worktree
herdr-scrum item focus S-1

# 手动关联 / 取消关联
herdr-scrum item link S-1 --workspace w1 --tab w1:t2 --pane w1:p2 --agent reviewer
herdr-scrum item unlink S-1

# 冲刺
herdr-scrum sprint start --name sprint-1 --days 14 --goal "ship M1" --capacity 20
herdr-scrum sprint schedule --name sprint-2 --days 14 --goal "下一轮" --capacity 20
herdr-scrum sprint start --from-planned sprint-2
herdr-scrum sprint edit --name sprint-1-renamed --days 10 --goal "新目标" --capacity 16
herdr-scrum sprint current      # 同时显示上次速率与下一个计划冲刺
herdr-scrum sprint close --goal-met partial --goal-note "export slipped"
herdr-scrum sprint cancel --reason "priorities changed"   # 不计入速率

# 预览,然后根据 agent 写好的 JSON 计划创建冲刺
herdr-scrum plan --from plan.json --doc docs/requirements/feature.md --dry-run --json
herdr-scrum plan --from plan.json --doc docs/requirements/feature.md
# 把新工作项和复用的 Backlog 项追加到活跃冲刺
herdr-scrum plan --from plan.json --mode append --dry-run --json
herdr-scrum plan --from plan.json --mode append

# 列出或查看已接受计划保存的需求文档
herdr-scrum requirements list --json
herdr-scrum requirements show sprint-2026-12-10

# 推送已合并的工作,只确认一次(见 review-and-merge.zh-CN.md#推送已合并的工作)
herdr-scrum push --dry-run
herdr-scrum push

# 站会报告(Markdown,可选输出到文件)
herdr-scrum standup
herdr-scrum standup --since 48h --out standup.md
herdr-scrum standup --json

# 每日点数快照与燃尽图(默认使用活跃冲刺)
herdr-scrum report snapshot
herdr-scrum report burndown
herdr-scrum report burndown --sprint sprint-1 --format json --out burndown.json

# 累积流图:每日各状态的工作项数量
herdr-scrum report cfd
herdr-scrum report cfd --sprint sprint-1 --format json --out cfd.json

# 速率、前置时间与周期时间
herdr-scrum report velocity --last 5
herdr-scrum report cycle --format json
herdr-scrum report flow --sprint sprint-1 --format json --out flow.json    # 各阶段耗时、按机器比较与合并能力
herdr-scrum report aging --hours 48 --stale          # 停留太久的在途工作
herdr-scrum report impediments --sprint sprint-1     # 每次阻塞的时段、原因和时长

# 回顾(docs/retro/<冲刺名>.md)与可跟踪的行动项
herdr-scrum retro write --draft      # 规划后端起草笔记,由你修改
herdr-scrum retro write --sprint sprint-1
herdr-scrum retro write --sprint sprint-1 --force --edit
herdr-scrum retro add-action --sprint sprint-1 "PR 控制在 300 行以内"
herdr-scrum retro actions            # 未完成的改进项(--all 包含历史)

# 冲刺评审:增量说明(docs/review/<sprint>.md)+ 反馈入 Backlog
herdr-scrum sprint review --feedback "导出 CSV" --feedback "搜索更快"
herdr-scrum sprint review --sprint sprint-1 --print
# `standup` 插件动作会在弹窗中打开同一份报告。

# 同步 Agent 状态并刷新工作区/窗格徽章
herdr-scrum sync --json
# 不打开 TUI 也持续同步;轮到你处理时通知,并捕获输出
herdr-scrum sync --watch --interval 10s --notify --capture
# 由 launchd 或 systemd 每分钟同步一次所有看板,并运行 Facilitator
herdr-scrum watch install
herdr-scrum watch status        # 是否正常、上次什么时候运行(--json)
herdr-scrum watch uninstall
# 做同样的事,但只在这条命令运行期间有效
herdr-scrum sync --watch --all-boards
herdr-scrum badges

# 导出看板
herdr-scrum export --format md
herdr-scrum export --format json --out board.json
herdr-scrum export --format csv --out board.csv
herdr-scrum export --format html --out board.html
herdr-scrum export --format json --include-events

# 导入 Backlog 工作项
herdr-scrum import markdown --from checklist.md --dry-run
herdr-scrum import github --repo owner/name --label scrum --dry-run
herdr-scrum import github --repo owner/name --label scrum

# 写入带版本号的完整看板备份(包含冲刺与事件历史)
herdr-scrum backup --out board-backup.json

# 恢复到全新的看板(slug 必须尚不存在)
herdr-scrum restore --from board-backup.json --as-slug demo-restored --repo-root "$PWD"

# 诊断与看板元数据
herdr-scrum boards                              # 含冲刺、进度和轮到你的数量
herdr-scrum boards --archived
herdr-scrum boards rename "我的新项目"          # 或 --board demo
herdr-scrum boards archive demo                 # 不再参与仓库自动解析
herdr-scrum boards unarchive demo
herdr-scrum boards delete demo                  # 连同全部数据删除;会先询问
herdr-scrum config list                         # 全部设置和现在的值(见 configuration.zh-CN.md)
herdr-scrum config template                     # 配置模板,可以从中抄需要的设置
herdr-scrum doctor
```

## 工作项

### 新工作项与冲刺

`item new` 默认加入当前活跃冲刺(`--sprint auto`);使用 `--sprint backlog` 可将工作项保留在产品 Backlog 中。

### 类型

`item new`、`item edit` 和 `item list` 的 `--kind` 表示工作项是哪一类工作。看板上的名称和命令行的值不同:

| `--kind` | 看板上 | 指什么 |
|---|---|---|
| `story` 或 `feature` | 功能 | 用户以后能做到或看到、以前不能的事 |
| `bug` 或 `fix` | 修复 | 没有按预期工作的地方 |
| `infra` | 基建 | 对工作本身所需的东西的改动:工具、CI、构建、部署 |
| `task` | 任务 | 不属于其他几类的工作;不写 `--kind` 时就是它 |
| `spike` | 调研 | 弄清一个问题,结果是答案 |
| `improvement` | 改进 | 改变团队的工作方式,例如回顾的[行动项](sprints.zh-CN.md#回顾) |

- `feature` 和 `fix` 是 `story` 和 `bug` 的另一种写法,[计划](sprints.zh-CN.md#根据文件规划冲刺)里也可以用。存下来的是 `story` 和 `bug`,`item list`、`item show`、导出和 `--json` 里也是这两个值。
- [卡片](board.zh-CN.md#卡片)在标题前显示类型,[泳道图](reports.zh-CN.md#泳道图)可以按类型分组。
- 类型不影响点数、速率和工作项的次序。

### 难度

工作项可以标明有多难做对,点数则说明工作量有多大:改动很多但一看就会的是简单,并发代码里很短的一处改动可能是困难。

| 难度 | 什么时候用 |
|---|---|
| `easy`(简单) | 一看就知道怎么改 |
| `medium`(中等) | 做法清楚,需要写代码和测试 |
| `hard`(困难) | 要先设计、跨多个模块,或者涉及并发、迁移、协议 |

- `item new` 和 `item edit` 用 `--difficulty` 设置,`item edit KEY --clear-difficulty` 清除。[看板的表单](board.zh-CN.md#表单)和[计划](sprints.zh-CN.md#根据文件规划冲刺)也可以。用[规划器](sprints.zh-CN.md#冲刺规划器)或技能拆分需求的 Agent 会给每一项标上难度。
- 可以不填。没有标明的工作项按中等看待,所以 `item list --difficulty medium` 也列出它们。
- `item show`、详情和导出都写明难度,[卡片](board.zh-CN.md#卡片)用标记表示它。列出的工作项里有标明难度的,`item list` 才有 `DIFF` 一列。加 `--json` 时,只有标明了难度的工作项才有 `difficulty` 字段。
- 难度不影响点数、容量、速率、报表和工作项的次序。
- [备份](#备份与恢复)和[转移到另一个看板](#转移到另一个看板)之后,难度还在。

### 编辑工作项

`item edit` 可以修改任何状态的工作项,用参数或者在[你的编辑器](board.zh-CN.md#使用编辑器)里改;看板上按 `e` 也会打开编辑器。一个字段和它的 `--clear-*` 参数不能在同一次编辑里同时给出。`--base-branch BRANCH` 在工作项上记录[基础分支](working-with-agents.zh-CN.md#基础分支),`--clear-base-branch` 清除记录,让设置重新生效;工作项的分支和上面的进度保持不变,下一次启动或派发会从新的基础分支继续。每次编辑改了什么,`item show` 和详情的历史里都有:

- `changed: points, acceptance` 写明改了哪些字段(中文界面为 `修改了:点数、验收标准`)。`changed by an agent: acceptance`(`由 Agent 修改:验收标准`)表示这次编辑来自为看板工作的 Agent 的 Herdr 窗格:为工作项启动的 Agent、审核 Agent 或收尾 Agent。其他的编辑都算你做的,包括你让自己的 Agent 做的。
- 描述或验收标准变了时,历史会保留改之前的原文。在 `item show KEY --json` 里,它在这个事件的 `edit.before` 中,原来没有内容时是 `null`;`edit.by_human` 说明这次编辑算不算你做的。[备份](#备份与恢复)里两者都有。
- `fields updated` 表示这次编辑没有改变任何内容,或者是历史还不写明字段时留下的。

工作开始之后改过的内容,会[给审核者看](review-and-merge.zh-CN.md#changed-criteria)。

### 移动与排序

状态机是严格的:`Ready → In Progress → Review → Done`。

`item move --to STATUS --key KEY ...` 在同一个 SQLite 事务中移动多个工作项;只要有一个非法流转,整批都会回滚。`item rank` 在相同的状态 + 优先级组内排序(`--top` 或 `--after KEY`),TUI 的 `[` / `]` 在 Backlog 里、以及对 Ready 里没有排队的工作项做同样的事。其余的,[看板用自己的顺序排列](board.zh-CN.md#列),`item list` 仍按 rank 排列。

### 过滤列表

`item list` 支持 `--kind`、`--label`(可重复,必须全部匹配)、`--priority`、[`--difficulty`](#难度)、`--machine`、`--text`(key、标题、描述、验收、外部引用、标签)与 `--limit`。

`item list --ready` 列出可以在这里着手做的 Ready 项:[阻塞项](#依赖)都已完成,不在[启动队列](working-with-agents.zh-CN.md#排队启动)里,也没有分配给其他[机器](#机器)。同时加上 `--machine` 时,列出分配给那台机器的。`--status ready` 列出全部 Ready 项。`START` 列对启动队列里的工作项显示 `queued`,正在启动它的 Agent 时显示 `starting`;加 `--json` 时,每一项都有与 `item show --json` 相同的 `queued_start`,不在队列里时是 `null`。`sprint current --json` 的每一项也有。

### 依赖

`item depend` 记录两个工作项之间的静态阻塞关系。[冲刺计划](sprints.zh-CN.md#根据文件规划冲刺)会在同一个事务里写入新建和复用的工作项的依赖;已经存在于看板上的工作项用 `item depend`。只要还有未归档的阻塞项未 Done 或 Cancelled,把工作项移动到 In Progress 或启动它就会被拒绝;已归档的阻塞项不再算作未完成。在 CLI 中可用 `--force` 绕过该保护,[排队启动](working-with-agents.zh-CN.md#排队启动)则会等到它们 Done 并且已经合并。这样的工作项你仍然可以接受,[自动接受](review-and-merge.zh-CN.md#自动接受automatic-acceptance)则会留给你决定。自依赖和循环会被拒绝;添加已有的依赖不会改变任何东西。它与运行时的 `Blocked` 状态不同:依赖是规划关系,不是 Agent 或人工阻塞。`item show` 会输出 `blocked_by` 与 `blocks`;TUI 用 `⛓` 标记仍有未完成阻塞项的卡片,在详情面板列出两个方向,并在阻塞项未完成时拒绝 `m` 移动到 In Progress。

在 TUI 中,按 `a` 可以为选中的工作项做同样的事。清单列出看板里的其他工作项,显示编号、状态和标题:已经依赖的排在最前,其次是未完成的。输入文字按编号或标题过滤,用 ↑/↓ 选择,按 `Space` 添加或移除依赖,立即保存。过滤文字正好是清单里某个工作项的编号时,光标就在这个工作项上,不论还有哪些工作项匹配:输入 `S-3` 再按 `Space`,改变的就是对 S-3 的依赖,即使 S-30 排在它前面。不区分大小写,编号前后的空格也不影响。过滤文字是其他内容时,光标在第一个匹配项上。会形成循环的选择会被拒绝,并说明是哪一项已经在等当前工作项。`Ctrl-U` 清空过滤,Enter 或 `Esc` 关闭清单。

### 机器

工作项可以分配给你的一台机器,这样在看板上就能看出它要由哪台电脑来做,[启动时](machines.zh-CN.md#在另一台机器上启动工作项)它的 Agent 也在那里启动。

- `item new --machine NAME` 和 `item edit KEY --machine NAME` 分配,`item edit KEY --clear-machine` 取消分配。在看板上按 `M`,对选中的工作项或所有标记项做同样的事。它列出这个看板用过的名称,包括只在工作项历史里出现过的;输入文字会过滤它们,输入的名称不在其中时就是一台新机器。这台电脑[连接了同步服务](machines.zh-CN.md#分配工作项)时,只能选择那里登记过的机器。
- 名称由 1 到 32 个小写字母、数字或连字符组成,例如 `mini`、`mac-studio`。
- `item show`、详情和[卡片](board.zh-CN.md#卡片)的标题下面会显示机器。列出的工作项里有分配过的,`item list` 才有 `MACHINE` 一列。加 `--json` 时,`machine` 是名称或 `null`。
- 每次分配、改派和取消都记入工作项的历史。
- 分配给其他机器的工作项不会误在这里启动:它在那台机器上启动;这台电脑没有连接同步服务时,就不启动。要在这里做,先取消分配,或者启动时用 `--on` 写这台电脑的名称。没有分配机器的工作项,可以[由队列选机器](machines.zh-CN.md#由队列选机器)。在共享看板上,没有分配机器的工作项开始以后会[记下这台电脑的名称](machines.zh-CN.md#没有分配机器的工作项)。
- 另一台机器正在做一个工作项时,不能改它的分配。`item take-back` 可以把它[收回](machines.zh-CN.md#收回工作项)。
- 在[启动队列](working-with-agents.zh-CN.md#排队启动)里等待或已关联本机 Agent 的工作项不能分配给其他机器。手动移动仍然可以。在队列里等另一台机器的工作项,取消排队之前分配不能改。
- [计划](sprints.zh-CN.md#根据文件规划冲刺)也可以分配工作项。备份、恢复和[转移到另一个看板](#转移到另一个看板)之后,分配还在;只因为[在那里开始](machines.zh-CN.md#没有分配机器的工作项)才有机器的除外。

### 父项与子项

任意工作项都可以作为另一个工作项的父项(不新增 `kind`)。`item new --parent KEY` 与 `item edit --parent KEY` / `--clear-parent` 设置或清除关联;自引用与循环会被拒绝。`item show --json` 返回 `"hierarchy": {"parent": "...", "children": [...]}`,TUI 详情面板会列出所选工作项的 `parent` / `children`。归档父项不会连带归档子项。

### 归档

`item archive` 会软归档工作项:数据与事件历史都保留,但从列表、看板、站会和导出中隐藏。归档还会释放受管理的 Herdr 标签页/徽章并清除关联,避免 Agent 在后台继续运行而无人注意。归档已进入流程的项(Ready、In Progress、Blocked、Review)会打印警告,因为它会退出冲刺统计。警告按工作项[所在列](working-with-agents.zh-CN.md#agent-在-review-里等你)称呼它,所以在 Review 里等待的项写 Blocked。若清除关联失败,工作项仍保持已归档,命令会打印警告;`--json` 仍然成功。`item unarchive` 让它重新可见。归档项仍可用 `item show` 查看、会被 `backup` 包含,但不会出现在 `item list --ready` 中。看板也可同样归档:归档看板不会参与仓库自动解析(需用 `--board <slug>` 或 `boards unarchive` 访问)。要彻底去掉一个看板和它的数据,请[删除它](#删除看板)。

### 转移到另一个看板

`item transfer` 把工作项复制或移动到另一个看板。新工作项落在目标看板的产品 Backlog 中,保留 kind、标题、描述、验收标准、优先级、点数、难度、标签、外部引用、截止日、估时、实际耗时与所分配的[机器](#机器)。链接、事件、依赖、父子关系和冲刺归属**不会**被复制。`--copy` 保留源工作项;原来的机器[不接受](machines.zh-CN.md#哪些机器接新的工作项)这个副本时,副本不分配机器,输出里会说明。不带 `--copy` 时源工作项会被归档(历史保留)并记录 `moved_to_board` 事件。目标看板必须存在且未归档。

### 截止日与时间

`--due` 接受 `YYYY-MM-DD`,解析失败会拒绝。能解析的其他写法,例如 `20270131` 或 `2027-01-31T10:00`,一律按 `2027-01-31` 保存和显示,在编辑器里填写时也一样。`--estimate` / `--spent` 以分钟计;用 `--clear-due`、`--clear-estimate`、`--clear-spent` 清除。`item show` 会打印这三项。[TUI 卡片](board.zh-CN.md#卡片)和详情面板会标出逾期的工作项;CLI 用 `item list --overdue` 过滤。Done 与 Cancelled 项不会显示为逾期。

## 导出与导入

`export` 将看板渲染为 Markdown、JSON、CSV 或 HTML;`--out` 写入文件。`--include-events` 会把事件历史加入 JSON 导出。工作项的状态和看板[所在列](working-with-agents.zh-CN.md#agent-在-review-里等你)一致;JSON 用 `waiting` 写明正在等待的 Agent。Markdown 先列出六个看板列,有已取消的工作项时最后再写一个 `## Cancelled` 小节;JSON、CSV 和 HTML 也包含它们。

`import markdown` 把未勾选的 `- [ ]` / `* [ ]` 列表项导入为 Backlog 工作项。`import github` 使用 `gh issue list`(需安装 `gh` 并运行 `gh auth login`);open issue 会转成 task(标签含 `bug` 时转成 bug),保留标签,把 `github:owner/repo#N` 写入 `external_ref`,并按该引用跳过已导入的 issue。issue 正文被视为不可信外部文本:写入 description 时带警告头,并截断到 8000 字符。两个导入器都支持 `--dry-run`、`--json`、`--sprint auto|current|backlog`,并报告导入的 key、跳过的引用与被截断的正文。

## 备份与恢复

`backup` 写入带版本号的 JSON 备份格式,内容是看板在同一时刻的样子:工作项及其事件、依赖和遗留事项,所有冲刺及其[燃尽图](reports.zh-CN.md#燃尽图)和[范围变更](sprints.zh-CN.md#时间盒范围与流动),以及 Product Goal;`--out` 写入文件。目标是普通文件或还不存在时,备份先写入同目录的临时文件再改名,所以写到一半失败时原来的同名文件仍在;目标是符号链接、管道或设备时直接写入。如果进程在写 `--out` 时被杀,它留下的临时文件会在下一次写入同一目标时、超过十分钟没人写之后被删除;其他文件和刚写的临时文件不动。`restore` 将备份插入以 `--as-slug` 指定的全新看板;该 slug 必须尚不存在,并且必须是 herdr-scrum 生成的格式:小写字母、数字和夹在中间的单个连字符,例如 `herdr-scrum`。备份中每个工作项编号必须是 `S-` 加数字,例如 `S-12`。`restore` 和 `--dry-run` 会拒绝不符合格式的值并说明是哪一个,不写入任何数据。看板里已有的 slug 和编号保持不变。`--repo-root` 可覆盖备份中的仓库路径,`--dry-run` 只校验并打印数量而不写入。

恢复后的看板没有以下内容:

- **Agent**:Herdr 的工作区/窗格/标签页/Agent 链接,以及 Agent 做到了第几步。恢复后需重新运行 `item start`。在 Agent 于 Review 里[等待确认](working-with-agents.zh-CN.md#agent-在-review-里等你)时生成的备份不会保留这份等待:恢复会在那时结束它,所以 `report impediments` 不会留下一条未结束的阻塞。
- **队列、校验、审核与合并**:在启动队列或[合并队列](review-and-merge.zh-CN.md#一次只合并一项)里等待的工作项,以及校验、审核和合并的结果。历史里仍写着它们是怎样结束的。
- **其他机器**:看板是否[共享](machines.zh-CN.md#共享看板)、派发给它们的工作项和从它们收到的内容。工作项仍分配给原来的机器。
- **看板自身的状态**:恢复后的看板不是已归档的,也不知道你已经收到过哪些[提醒](facilitator-and-notifications.zh-CN.md)。
- **不在数据库里的内容**:配置、你没有保存的内容,以及仓库里的文件,例如需求文档。

旧版本的备份仍可恢复。如果备份里还没有燃尽图,恢复后的冲刺也没有;其中进行中的冲刺关闭时,备份之前加入或移出的工作项不计入范围变更。Rework 会保留被退回的提交,恢复后也是如此,所以自动审核不会把同一个提交再审一次;没有这个字段的旧备份照常恢复。

配置 `[backup] dir` 且间隔已到时,`sync`(含 `--watch`)与 TUI 启动会写入自动备份。文件名为 `board-<slug>-<YYYYMMDD-HHMMSS>.json`,格式与 `backup` 相同,并保留最新的 `keep` 份。文件写完整之后才会有这个名字,在那之前以 `.tmp` 结尾;没能写完的(例如进程被杀)会由之后的 `sync` 删除。升级 schema 之前的备份是另一种,见[退回旧版本](updating.zh-CN.md#退回旧版本)。

```toml
[backup]
dir = "/path/to/backups"   # 省略则关闭自动备份
interval_hours = 24        # 1..=720
keep = 7                   # 1..=100
```

## 删除看板

`boards delete <slug|编号>` 删除一个看板和属于它的全部数据:工作项、历史、冲刺、Product Goal、审核、遗留事项,以及你在[编辑器](board.zh-CN.md#使用编辑器)或表单里写了但没有保存的内容。看板必须写明,在它自己的仓库里也一样。已归档的看板和目录已不存在的看板都能删除。

命令先显示看板、它的仓库、工作项数和冲刺数,并逐份列出没能保存的内容和所在文件,因为任何备份里都没有它们;然后要求输入 slug。`--yes` 跳过询问;不在终端里运行时必须带上它。

- 设置了 `[backup] dir` 时,会先在那里写一份最后的备份,并打印它的路径和恢复看板的 `restore` 命令;[恢复](#备份与恢复)时不包含的内容除外。
- 没有设置时没有备份,看板无法恢复。命令会在询问之前说明。
- `--with-backups` 不写备份,并把这个看板的自动备份一起删掉。你用 `backup --out` 写的文件会保留;[升级之前](updating.zh-CN.md#退回旧版本)整个数据库的备份也会保留,其中仍有这个看板。

有工作项关联着 Agent,正在校验、审核、合并,或者在[合并队列](review-and-merge.zh-CN.md#一次只合并一项)里等待时,命令会拒绝;有一份没能保存的内容正在编辑器里打开时也会拒绝。命令会逐一列出原因。配置文件无法读取时同样会拒绝,因为这时不知道备份目录在哪里。[共享看板](machines.zh-CN.md#共享看板)要先运行 `boards unshare` 才能删除;显示着[另一台机器的看板](machines.zh-CN.md#在另一台机器上打开看板)时,要先运行 `boards leave`。

如果有窗口正开着这个看板,它会[说明看板已被删除](board.zh-CN.md#所有看板);正在同步它的 [`sync --watch`](facilitator-and-notifications.zh-CN.md#sync---watch) 会结束。

仓库里的文件、分支和 worktree 都会保留,Herdr 中打开的工作区和 `[boards.<slug>]` 配置也会保留,后者由 `doctor` 指出。之后在该仓库里运行需要看板的命令,会新建一个空看板;如果不希望这样,请改用[归档](#归档)。
