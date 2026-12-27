# herdr-scrum

一个面向 Agent 工作的轻量级个人 Scrum 看板,以 [Herdr](https://herdr.dev) 插件形式构建。

> 本文件是 [README.md](README.md) 的简体中文翻译。两者如有出入,以英文版为准。

> 状态:**0.3.0 / M12**。SQLite 存储、工作项/冲刺 CLI、共享工作区 / 独立工作区 / worktree 启动、状态同步、Agent 审核与收尾门禁、完成定义与就绪定义、Sprint Review 与回顾、Facilitator、站会/燃尽/速率/周期报告、徽章、`$EDITOR` 编辑、依赖、父子层级、归档、批量移动、截止日、跨看板转移、导入导出、主题、键位、本地化、后续消息、后台同步与自动备份均已可用。

## 功能

- 六列看板:Backlog(待办)/ Ready(就绪)/ In Progress(进行中)/ Blocked(阻塞)/ Review(评审)/ Done(完成)
- 冲刺时间盒、速率、每日站会、冲刺关闭(未完成工作项返回 Backlog)
- 将工作项关联到 Herdr 工作区 / 标签页 / 窗格 / Agent
- 将工作项作为标签页启动到看板的共享 Herdr 工作区 + 编码 Agent
  (默认每个看板一个工作区;`per-item` 为每个工作项创建独立工作区,
  `worktree` 则为每个工作项提供独立的 Git 检出)
- Agent 完工时附上总结报告;只是停下的工作项会被标明
- Agent 状态一变就会回传到看板,看板关着也一样,但 **Done 默认必须由人工确认**。可选地为 Review
  工作项启动独立的 Agent 审核;审核通过仍可保留人工确认,或通过
  `review.auto_done` 自动接受。
- 可选的自动审核(`[review] auto`):Agent 一报告完工,就运行完成定义的校验,再请独立的 Agent 审核;
  没通过就退回给原来的 Agent,最多连续 `max_rework` 次。启动和接受由你决定;同时开启 `auto_done` 时,审核通过的工作项
  会自动接受并合并
- 接受之前,用你自己选的 diff 工具查看工作项的改动
- 审核者和 Agent 把建议和已知限制留作遗留事项,由你转为 Product Backlog 里的工作项或标记为不处理
- 可选的 Review → Done 收尾门禁:配置的 Agent 先把 worktree 分支与基础分支合在一起测试,
  随后由 CLI 合并、移除 worktree、把工作项移入 Done、删除已合并的分支,最后关闭实现 agent 的
  workspace/tab/pane。
- 每个标签页的窗格元数据徽章,外加工作区级汇总,使任务状态在
  Herdr 侧边栏中可见
- 带 `--json` 的 CLI,Agent 也可以通过它创建和移动工作项

## 环境要求

- Herdr `>= 0.9.5`
- Rust `1.89+`(Herdr 从源码构建插件)
- macOS 或 Linux

## 安装

herdr-scrum 已发布到 Herdr 插件市场,可以直接安装:

```bash
herdr plugin install maybewaityou/herdr-scrum --yes
```

`--yes`(简写 `-y`)会跳过安装确认,适合脚本和 Agent 工作流;追加 `--ref vX.Y.Z` 可固定版本。Herdr 会按 manifest 的 `[[build]]` 从源码构建(没有跳过构建的选项),之后可用 `herdr plugin update` 更新从 GitHub 安装的插件。

Herdr 不会把插件加进 `PATH`。想直接用 `herdr-scrum` 调用 CLI,给已安装的版本建一次软链接即可(`~/.local/bin` 要在你的 `PATH` 里):

```bash
ln -s "$(herdr plugin list --plugin maybewaityou.scrum --json |
  jq -r '.result.plugins[0].plugin_root')/target/release/herdr-scrum" ~/.local/bin/
```

每次 `herdr plugin update` 都会装进新目录,装完会让这个软链接指向新版本。[后台定时任务](#后台定时任务)也会跟着更新。卸载插件之前,先用 `herdr-scrum watch uninstall` 移除定时任务。

想确认更新是否生效,运行 `herdr-scrum --version`。它会显示构建时的提交,例如 `herdr-scrum 0.3.0 (6f2e672)`;`doctor` 的第一行也是它。Herdr 安装的是哪个提交,可以用 `herdr plugin list` 查看。源码不带 Git 信息时只显示版本号;调试版本显示 `(debug)`,不显示提交。

### 退回旧版本

新版本可能会修改数据库的 schema,而旧版本未必能使用改过的数据库。因此新版本的第一条命令会先备份数据库,再升级它。如果备份失败(例如磁盘已满),数据库保持原样,命令会说明原因。

备份是完整的 SQLite 文件,和 `scrum.db` 一起放在状态目录里(`herdr-scrum doctor` 会打印路径)。`scrum-v20-20261226-153000.db` 的 schema 是 v20,备份于 UTC 时间 2026-12-26 15:30:00。只保留最近 3 份;想长期保留某一份,把它改名即可。哪个版本引入了哪个 schema,见 [CHANGELOG](CHANGELOG.md)。

以退回 0.3.0(schema v20)为例:

1. 关闭看板,停掉所有 `herdr-scrum sync --watch`,并运行 `herdr-scrum watch uninstall`,否则后台定时任务会在一分钟内把数据库再升级一次。完成之前不要让 Agent 使用看板。
2. 先安装旧版本,否则新版本会把备份再升级一次:

   ```bash
   herdr plugin install maybewaityou/herdr-scrum --ref v0.3.0 --yes
   ```

3. 用备份替换数据库。`scrum.db-wal` 和 `scrum.db-shm` 属于升级后的数据库,必须一起移走:

   ```bash
   cd ~/.local/state/herdr/plugins/maybewaityou.scrum
   mkdir upgraded && mv scrum.db* upgraded/
   cp scrum-v20-20261226-153000.db scrum.db
   ```

升级之后的改动只保存在 `upgraded/` 里,不再需要时删除它。

## 本地开发

```bash
cargo build --release
./target/release/herdr-scrum doctor
herdr plugin link ~/Projects/herdr-scrum
herdr plugin action list --plugin maybewaityou.scrum
```

`herdr plugin link` 不会执行构建命令;请先自行构建二进制文件。

从 Herdr 打开看板,或运行:

```bash
./target/release/herdr-scrum board
```

调试构建(`cargo run`)会拒绝打开你的真实看板,因为打开时会迁移数据库 schema。请给它一个临时数据库:

```bash
T=$(mktemp -d) && mkdir "$T/state" "$T/config"
HERDR_PLUGIN_STATE_DIR="$T/state" HERDR_PLUGIN_CONFIG_DIR="$T/config" cargo run -- board
```

## 键位绑定

Herdr 0.9.5 把键位绑定放在用户配置中,而不是插件清单里。把下面内容加入 `~/.config/herdr/config.toml`:

```toml
[[keys.command]]
key = "prefix+alt+s"
type = "plugin_action"
command = "maybewaityou.scrum.board"
description = "Scrum board"

[[keys.command]]
key = "prefix+alt+t"
type = "plugin_action"
command = "maybewaityou.scrum.standup"
description = "Scrum standup"
```

这里刻意避开了 `prefix+s`,因为作者的 Herdr 配置用它来打开 `settings`。你也可以随时用下面的命令打开看板:

```bash
herdr plugin action invoke maybewaityou.scrum.board
```

每个看板只会打开一个 overlay 窗格,而且它跟着你走:看板已打开时,再按快捷键会把它移到你当前所在的窗格(在别的标签页或工作区也一样),已经输入的内容和选中的工作项都还在;它离开的标签页恢复原样。按 `q` 回到按快捷键的那个窗格,原本放大的会恢复放大。如果 Herdr 无法移动它,快捷键会带你去看板所在的地方。工作项的标签页或工作区关闭时(例如合并完成后),开在里面的看板会先移到单独的标签页。

更新插件不会重启已经打开的看板,它会继续运行旧版本。更新后看板下一次刷新时,状态行下方的边框会提示有新版本:确认没有写到一半的内容后,按 `q` 退出,再重新打开看板。只按快捷键的话,移过来的还是旧版本。

## 命令

全局参数 `--board <slug|id>` 用于选择看板;省略时使用当前仓库的看板,首次使用时自动创建。`item list` 这类只读命令和 dry run 既不创建看板,也不创建数据库。

- 仓库按路径区分。两个文件夹都叫 `api` 时,先建的看板 slug 是 `api`,后一个是 `api-2`。名字里没有 ASCII 字母和数字(例如全是中文)时,slug 依次是 `default`、`default-2`……,看板名称仍显示文件夹名。`herdr-scrum boards` 会列出所有看板和各自的进展,[在看板上按 `o`](#all-boards) 也可以。
- 仓库移动后,看板会跟过去,在新位置运行的第一个命令用一行提示说明;用 `--board` 或 `default_board` 选中该看板时也一样。它只认完全相同的文件夹名,所以改了名的文件夹会得到新看板。已归档的看板不会跟随。
- `boards` 和 `doctor` 会标出目录已不存在的看板。

```bash
# 看板(按 ? 查看完整键位参考 · q 退出 · hjkl 导航 ·
#       y 轮到你 · o 所有看板 · n 新建 · s 启动 · f 跳转 · D 查看改动 · m 移动 · d 完成 · / 过滤 · r 重载)
herdr-scrum board
herdr-scrum --board demo board

# 工作项
herdr-scrum item new "Fix login timeout" --points 3
herdr-scrum item new "Write spike notes" --kind spike --sprint backlog
herdr-scrum item list
herdr-scrum item list --status review --json
herdr-scrum item show S-1
herdr-scrum item move S-1 ready
herdr-scrum item move S-1 in-progress
herdr-scrum item move S-1 review
herdr-scrum item move S-1 review --summary "加了重试;测试通过"   # Completion Report
herdr-scrum item move S-1 review --summary-file -   # 从标准输入读取总结
herdr-scrum item move S-1 review --summary "..." --follow-up "超过 1 GB 的上传很慢"
herdr-scrum item check S-1              # 在 Review 中运行完成定义的校验
herdr-scrum item move S-1 done
herdr-scrum item block S-1 --reason "need API key"
herdr-scrum item unblock S-1

# 独立 Agent 审核(由人发起;详见下文「Agent 审核」)
herdr-scrum item review start S-1 --agent claude
herdr-scrum item review show S-1
# 审核 Agent 使用任务简介中的 token 回写结论:
herdr-scrum item review finish S-1 --verdict approved --note "tests pass" \
  --criteria-json '[{"index":1,"met":true,"note":"手动测过"}]' --token <token>
herdr-scrum item review cancel S-1

# 遗留事项:Agent 留待以后处理的内容(见下文「遗留事项」)
herdr-scrum follow-up list              # --all 包含已处理的
herdr-scrum follow-up file 3            # 转为 Product Backlog 里的工作项
herdr-scrum follow-up dismiss 4

# Review → Done 收尾(配置 [finalize] 时)
herdr-scrum item move S-1 done          # 启动收尾 Agent,工作项仍在 Review
herdr-scrum item finalize show S-1
herdr-scrum item move S-1 done --force  # 跳过合并/清理,立即接受

# 依赖:S-2 等待 S-1
herdr-scrum item depend S-2 --on S-1
herdr-scrum item undepend S-2 --on S-1
herdr-scrum item list --ready            # 阻塞项都已完成、可开始的 Ready 项
herdr-scrum item move S-2 in-progress --force   # 绕过依赖检查

# 批量移动(单事务)与同一优先级组内的手动排序
herdr-scrum item move --to ready --key S-1 --key S-2
herdr-scrum item rank S-2 --top
herdr-scrum item rank S-2 --after S-1

# 过滤:类型、标签(可重复)、优先级、全文、数量上限
herdr-scrum item list --kind bug --label api --priority 2 --text timeout --limit 20
herdr-scrum item list --overdue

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

# 编辑字段;不带参数时打开 $EDITOR
herdr-scrum item edit S-1 --title "New title" --points 5 --priority 1
herdr-scrum item edit S-1 --external-ref github:owner/repo#123
herdr-scrum item edit S-1          # 打开 $VISUAL / $EDITOR / vi

# 父子 / 子任务层级(任意工作项都可作为父项)
herdr-scrum item new "Add pagination" --parent S-3
herdr-scrum item edit S-4 --parent S-3
herdr-scrum item edit S-4 --clear-parent

# 将 Ready 工作项作为标签页 + Agent 启动(先试运行)
herdr-scrum item start S-1 --agent claude --dry-run
herdr-scrum item start S-1 --agent claude
# 同时启动多个工作项,每项一个 Agent
herdr-scrum item start S-1 S-2 S-3
# 原生的 Agent 参数放在 `--` 之后;多个参数请重复 --agent-arg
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
herdr-scrum sprint cancel --reason "priorities changed"   # not counted in velocity

# 预览,然后根据 agent 写好的 JSON 计划创建冲刺
herdr-scrum plan --from plan.json --doc docs/requirements/feature.md --dry-run --json
herdr-scrum plan --from plan.json --doc docs/requirements/feature.md
# 把新工作项和复用的 Backlog 项追加到活跃冲刺
herdr-scrum plan --from plan.json --mode append --dry-run --json
herdr-scrum plan --from plan.json --mode append

# 列出或查看已接受计划保存的需求文档
herdr-scrum requirements list --json
herdr-scrum requirements show sprint-2026-12-10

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
herdr-scrum report aging --hours 48 --stale          # in-flight work sitting too long
herdr-scrum report impediments --sprint sprint-1     # blocked periods, reasons, durations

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
herdr-scrum doctor
```

`item new` 默认加入当前活跃冲刺(`--sprint auto`);使用 `--sprint backlog` 可将工作项保留在产品 Backlog 中。`sprint close` 会把未完成的冲刺工作项返回 Backlog,并记录速率。已归档的未完成项保持归档(保留原冲刺与状态),并在关闭摘要中单独报告,不会被重新打开。

### 根据文件规划冲刺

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
      "labels": ["api"],
      "description": "要做什么",
      "acceptance": "- 如何验证\n- 每条标准一个列表项",
      "existing_key": null
    }
  ]
}
```

- `--from <FILE|->` 读取计划;`-` 表示 stdin。
- `--doc <FILE>` 附加 Markdown 需求文档,保存到 `docs/requirements/<冲刺名>.md`。也可以改用计划里的 `requirements` 字段;两者同时提供会报错。路径会写入冲刺,`requirements list` 会标记为 `linked`。
- `--mode new`(默认)创建新冲刺;`--mode append` 把计划追加到活跃冲刺,不会新建冲刺。
- 设置 `"existing_key": "S-3"` 可把已有的 Backlog 工作项拉进冲刺,而不是重复创建。未知 key 会中止整个计划;Done 与 Cancelled 项不可复用。
- `--dry-run` 只校验并打印预览,包括哪些项会被复用。
- 不带 `--dry-run` 时,先写需求文档,再在同一个 SQLite 事务中创建冲刺和全部工作项。new 模式会拒绝已有活跃冲刺;append 模式要求存在活跃冲刺。
- `--name` 默认 `sprint-YYYY-MM-DD`;`--days` 覆盖计划中的 `days`(append 模式不接受 `--name`/`--days`)。

看板里还没有任何工作项时,中间会说明怎样开始:`n` 新建工作项,`G` 和[规划器](#冲刺规划器)一起规划冲刺,`?` 查看所有按键。显示的是你在 `[keys]` 里设置的按键;有了第一个工作项后就不再显示。

看板打开时显示**当前工作**:所有未完成的工作项,加上活跃冲刺中已完成或已取消的工作项。冲刺关闭或启动后(包括通过 CLI 或另一个看板),这个视图会自动跟上。没有活跃冲刺时,只隐藏已结束的冲刺中已完成或已取消的工作项,所以从不使用冲刺的看板会显示全部工作项。标题栏写明当前是哪种视图。

标题栏还显示冲刺完成了多少、还剩几天,例如 `12/40点 · 剩 3 天`。这里指活跃冲刺,或你正在查看的那个冲刺;历史冲刺显示它结束时的结果。点数和燃尽图、`sprint close` 一致:已取消的不算,已归档的只有完成了才算。冲刺没有任何点数时改为数工作项,例如 `3/5 项`。窗口太窄放不下时,先省略冲刺日期,再省略 Product Goal,然后是看板和冲刺的名称。

Backlog 列放还没排进冲刺的工作项。已排进活跃冲刺、但还没有 Ready 的工作项也留在这一列,卡片上标有 `本次冲刺`。

Done 列把最近完成的工作项放在最上面。它前面的各列按优先级排列,用 `[` / `]` 可以在同一优先级内调整顺序。

卡片只显示浏览看板时需要的信息,其余的在详情里:

```
S-5 ◎ 5点·P1·12分钟   编号、标记、点数、优先级和时长
  重排卡片：标题缩    标题，最多两行
  进、最多两行，不…
  ⚠ 需要你处理        需要你处理的排在最前
  ● 工作中            Agent 的状态
  截止 2026-12-31     校验、审核、合并、截止日期
```

标记有三种:`✓` 是已标记的工作项,`⛓` 是还在等其他工作项完成的,`◎` 是服务于冲刺目标的。

In Progress、Blocked 和 Review 的卡片还显示时长,例如 `12分钟`、`3小时`、`2天`。它表示当前这一步持续了多久,方便看出哪个 Agent 可能卡住了、哪一项已经等了一天。时长从最后一次状态变化算起;有校验、审核或合并在进行时,从它开始算起。不用操作,时长会自己更新。

列太窄时,第一行会缩短成 `5·P1·12分钟`;还放不下就先省略时长,再省略点数。列标题则缩短状态名,保留完整的数量,例如 `进… (12)`。

一列放不下时,下边框显示还有几项看不到:`↑ 2  ↓ 13` 表示上面还有两项,下面还有十三项。列按整张卡片滚动,选中的卡片要移出屏幕时才滚动。刷新后,屏幕上还是原来那些卡片,选中的也还是同一项;停在顶部的列仍在顶部,会显示新来的工作项。用 `h` / `l` 离开一列再回来,选中的还是原来那一项;它已经不在这一列时,选中位置相近的一项。

<a id="your-turn"></a>
有工作项在等你时,标题栏最前面显示数量,例如 `⚠ 轮到你：3（y）`。它统计整个看板,屏幕外的、被过滤挡住的、不在当前所看冲刺里的都算。按 `y` 按列的顺序选中下一个,到最后一个之后回到第一个。要选的工作项被过滤挡住时,先清除过滤;当前视图里缺少轮到你的工作项时,看板回到**当前工作**。下面这些情况都算:

- 工作项等你接受,或者审核、合并结束了但没有成功;
- Agent 运行了 `item block`,或没有报告就停下;
- 自动审核或自动接受停下来,留给你处理;
- 实现 Agent、审核者或收尾 Agent 处于 Waiting for Approval,从一开始就算。

规则和[通知](#通知)相同,但不需要打开任何设置,而且不管等了多久,你处理之前一直都算。有人正在处理的不算,你自己阻塞或自己移到 Review 的也不算。你取消审核或合并后,工作项和之前一样等你处理。

<a id="all-boards"></a>
按 `o` 列出所有未归档的看板:

```text
╭ 看板 · 1/3 ──────────────────────────────────────────────────────────╮
│▸ billing-service  ⚠ 轮到你：2                                        │
│    invoices · 8/29点 · 剩 4 天 · 进行中 1 · 阻塞 1                   │
│  herdr-scrum  •                                                      │
│    sprint-12 · 12/40点 · 剩 3 天 · 进行中 3 · 阻塞 0                 │
│  website                                                             │
│    无活跃冲刺 · 进行中 0 · 阻塞 0                                    │
╰──────────────────────────────────────────────────────────────────────╯
```

数字与打开各个看板时看到的一致。有事在等你的看板排在前面,`•` 标出当前看板。Enter 切换到选中的看板,Esc 留在原来的看板。其他看板有事在等你时,标题栏会显示总数,例如 `其他看板：2（o）`。

- 切换在同一个面板里进行,`[boards.<slug>]` 的设置以当前看板为准。之后在新看板的仓库里按快捷键,会带来这个面板;在原看板的仓库里按,会另开一个。两个面板显示同一个看板时,优先用你所在标签页里的那个。
- 每个看板各自保留过滤、标记、选中的工作项和草稿,直到你退出。
- 正在进行的启动、合并或消息发送会继续。状态行会说明,例如 `api：启动中 S-1`,结束后变成 `api：有结果待查看`。结果只在它所属的看板上显示,你回去时就能看到。没等结束就退出,和在那个看板上直接退出一样。
- 只有屏幕上的看板会照看自己的 Agent。其他看板和没有打开时一样:Agent 的状态变化由插件的事件钩子写入,自动审核由[后台定时任务](#后台定时任务)继续推进。

看板可以不借助 CLI 完成整个冲刺循环:

- `S` 打开冲刺表单:天数、目标和 **start now / plan only** 模式。已有活跃冲刺时表单默认 plan only;在 `[ Start sprint ]` 或 `[ Schedule sprint ]` 上按 Enter 提交
- `E` 编辑活跃冲刺,或正在查看的计划冲刺(名称、天数、目标)
- `X` 请求确认后关闭冲刺(显示已完成点数、有多少未完成工作项返回 Backlog,以及多少项保持归档)
- `P` 在活跃冲刺与 Backlog 之间切换所选工作项;有标记的工作项时,[一起处理所有标记项](#marked-items)
- `a` 选择所选工作项的[依赖](#dependencies)
- `V` 选择看板显示什么:**当前工作**、**全部工作项**或某个冲刺(最新的在前);↑/↓ 选择,Enter 切换,Esc 关闭。看板会一直保持你选的视图,直到你重新选择,或在这个看板上启动冲刺。已关闭的冲刺是只读的
- `G` 打开冲刺规划器(见下文)

### 冲刺规划器

`G` 打开一个全屏、多轮的需求对话。输入该冲刺要达成的目标;助手会提出澄清问题。当需求足够清晰时,按 `Ctrl+G`:助手会被要求输出一份严格的 JSON 计划,随后打开一个包含目标、时间盒和工作项的预览。

- `y` / Enter 开始冲刺,并在**同一个 SQLite 事务**中创建所有工作项,因此坏计划不会留下空冲刺
- `n` / Esc 返回对话继续完善
- `Ctrl+L` 清空整个对话并开始一个全新的无头会话
- Esc 关闭规划器但保留对话;`G` 可重新打开。还没发送的消息会被放弃,所以 Esc 会[先提示](#esc-in-a-form)

当已有活跃冲刺时,规划器会拒绝生成;请先用 `X` 关闭。它不会启动 Herdr Agent:每一轮都会用所选的无头规划器运行对话、看板元数据、未进入冲刺的 Backlog,以及(在已安装时)所选工作流技能的内容,并禁用具备写入能力的工具。若计划中的工作项设置了 `existing_key`,接受预览时会把对应 Backlog 项移入新冲刺,而不是重复创建。

#### 需求工作流技能

规划器在一轮开始时,会检查是否安装了 [`mattpocock/skills`][matt-skills] 或 [`superpowers`][superpowers];若已安装,就把该技能集的需求工作流嵌入系统提示词中(`grilling` 中的访谈者、`to-spec` 中的规格模板,或 `brainstorming` 的设计对话)。两者都安装时,**Matt Pocock 的技能优先**。检测会查看 `~/.claude/skills`、`~/.agents/skills`,以及 `~/.claude/plugins/installed_plugins.json` 中列出的每个插件(遵循 `CLAUDE_CONFIG_DIR`)。

启用工作流后,最终 JSON 还会包含一个 `requirements` 字段:完整的需求文档(Markdown)。接受计划时,它会写入看板仓库中的 `docs/requirements/<sprint-name>.md`(若文件已存在,则追加 `-2`、`-3`、… 后缀)。文档在冲刺事务之前写入;若保存失败,预览会保持打开,以便修复问题后重试。每个后端都以禁用写入能力的方式运行(`pi`/`omp` 使用 `--no-tools`,Claude Code 使用 `--tools ""`,Codex 使用 `--sandbox read-only`);文档由本应用写入。

将 `skills` 设为 `"auto"`(默认)、`"mattpocock"`、`"superpowers"` 或 `"off"` 可覆盖检测:

```toml
[sprint_planner]
backend = "pi"      # pi | claude | codex | omp
timeout_secs = 180
skills = "auto"
```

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

`item start` 要求工作项处于 **Ready** 状态,且看板关联了仓库。在默认的 `shared` 模式下,它会把看板绑定到一个名为 `<board name> · scrum` 的 Herdr 工作区,为工作项打开一个标签页(标签为 `[S-12] title`),在该标签页中启动 Agent,发送生成的任务简介,并把工作项关联到工作区/标签页/窗格/Agent。在 `herdr agent list` 里,这个 Agent 叫 `scrum-<board-slug>-s-12`,审核和收尾的 Agent 以 `review-`、`finalize-` 开头(Herdr 的名字最多 32 个字符,放不下时会缩短看板名)。之后的启动会复用同一工作区并再开一个标签页,于是项目的所有 Agent 都在一起。工作区创建后,其根标签页会被重命名并用于第一个工作项,避免留下空标签页。如果共享工作区已被关闭,下次启动会重新创建它;并发的首次启动会通过 SQLite 原子化解决(竞争失败的一方会关闭自己重复创建的工作区)。

在插件配置中设置 `workspace_mode = "per-item"` 可保留旧行为:每次启动都创建独立工作区,并且不单独跟踪标签页。

设置 `workspace_mode = "worktree"` 可让每个工作项拥有独立的 Git 检出。首次启动会创建(或检出)名为 `scrum/<board-slug>/<item-key>` 的分支,把该 worktree 作为独立 Herdr 工作区打开(与仓库工作区归入同一组),并在其中运行 Agent;任务简介里的 `{repo_root}` 会指向 worktree 路径。重复启动同一工作项时按分支复用已有 worktree,不会堆积新检出;启动失败时只回滚 Herdr 标签页/工作区,检出和未提交的改动都会保留。该模式**不会自动删除** worktree 和分支:配置 `[finalize] agent` 后,Review → Done 门禁会在合并后自动移除两者;否则合并后请用 `herdr worktree remove --workspace <id>`(或 `git worktree remove <path>`)和 `git branch -d <分支>` 清理。在 worktree 内,`herdr-scrum` 和看板快捷键使用主检出的看板。只有主检出没有看板,或该 worktree 在旧版本里已经有了自己的看板时,才使用以 worktree 命名的看板;用 `herdr-scrum boards archive <slug>` 归档后者,就会改用仓库的看板。若看板的 `repo_root` 不在 Git 工作树内(例如一个包含多个仓库的工作区目录),启动会回退到默认的 `shared` 模式并给出警告,而不是直接失败。

新的工作项分支从该工作项的**基础分支(Base Branch)**切出,与主检出停在哪个分支无关。基础分支依次取 `[boards.<slug>.worktree] base_branch`、全局的 `[worktree] base_branch`、主检出的当前分支。启动时会把它记录在工作项上,审核 diff 和 finalize 合并都使用记录的分支,所以之后修改配置只影响后来启动的工作项。只要工作项分支还在,重新启动就沿用原来的基础分支。`item show` 和 TUI 详情会显示它。该分支在本地不存在,或者没有配置而主检出处于 detached HEAD 时,启动会被拒绝。`shared` 与 `per-item` 模式没有需要合并的分支,因此也没有基础分支。

新 worktree 里只有 Git 跟踪的文件,没有 `.env`、`node_modules` 这类内容。启动 Agent 之前会先做两步准备:

1. 主检出的根目录有 `.worktreeinclude` 时,从主检出复制**既**匹配它、**又**被 Git 忽略的文件。语法与 `.gitignore` 相同:

   ```gitignore
   .env*
   !.env.example
   node_modules/
   ```

   worktree 里已有的内容保持不变。符号链接仍复制为链接,检出内部的其他 Git 仓库会跳过。工作项分支没有忽略的文件不会复制,以免 Agent 把它提交进去;启动时会用警告列出这些文件。
2. 在 worktree 里用 `sh` 运行 `[worktree] setup` 命令(例如 `pnpm install`)。[你的 shell 能找到的程序](#path-of-setup-and-checks),它也能找到。

任意一步失败,或者超过 `setup_timeout_secs`(默认 600 秒),就不会启动 Agent,工作项留在 Ready。错误信息以命令最后的输出结尾,并作为 `preparation_failed` 事件保存在工作项历史里。每次启动都会重新执行这两步,所以排除原因后直接再启动即可;也因此,这个命令要能在已经准备过的 worktree 里重复运行。因超时、Ctrl-C 或退出 TUI 而中断时,setup 和它启动的所有进程会一起停止。审核和收尾的 Agent 直接使用 worktree 的现状,不再准备。

<a id="path-of-setup-and-checks"></a>
**setup 和[完成定义](#完成定义definition-of-done)的校验用哪个 `PATH`。** 在终端里,以及在自动审核的标签页里,用的就是那里的 `PATH`,包括 `nvm use` 或虚拟环境做的改动。在 Herdr 里打开的看板由 Herdr 服务端启动,服务端的 `PATH` 里往往没有 nvm、bun 或 Homebrew。所以在这样的看板和插件的钩子里,它们用你的 shell 的 `PATH`:

- 第一次要运行 setup 或校验时,herdr-scrum 以登录且交互的方式启动一次 `$SHELL`,只取它的 `PATH`,不带入其他环境变量。zsh、bash 和 fish 都可以。改了 shell 的启动文件后,按 `q` 退出看板再重新打开。
- 这个 shell 没有终端:启动文件输出的内容不会显示,里面的提问也得不到回答。取到 `PATH` 后,或者满 10 秒时,它和它启动的所有进程都会被停止。
- 取不到,或者没有设置 `$SHELL` 时,用 Herdr 服务端的 `PATH`。如果命令这时失败,输出的最后一行会说明这一点。

worktree 模式下审核 diff 与 finalize 合并都以 commit 为准,因此内置任务简报会要求 Agent 在完成前把改动提交到该工作项的分支;移动进入 Review 时,如果检出仍有未提交改动会打印警告(但不阻止移动),审核提示词也会要求审核者额外检查 `git status` / `git diff HEAD`。`shared` 与 `per-item` 模式下审核者直接查看工作树、finalize 也没有分支可合并,所以简报不要求提交;若你仍要提交,请只暂存属于该工作项的文件,因为检出中可能还有别的工作项的在途改动。

使用 `--dry-run` 可以只查看提示词和标签而不改动任何东西。将工作项移回 Ready(或 Backlog/Cancelled)会清除其关联;在共享模式下,受管理的标签页也会关闭。若关联的 Agent 已不存在,该失效关联会被自动清除,而不会阻塞下一次启动。在 TUI 中,Agent 字段是 herdr 所支持类型的下拉框:Enter/Space 打开,↑/↓ 或 j/k 选择,Enter 确认。若 `default_agent_kind` 不在内置列表中,它仍会排在最前面,以便自定义值依然可选。

TUI 在工作线程中执行真正的启动:按下 Start 后启动对话框立即关闭,准备 worktree 和启动 Agent 期间看板保持响应,顶部状态栏显示 `启动中 S-1` 直到关联落地。卡片和详情会显示当前步骤和已用时间,例如 `正在运行 setup… 42 秒`;CLI 则把每一步输出到 stderr。对已在启动中的工作项再次按 Start 会被忽略,SQLite 的关联步骤也会拒绝第二次启动,作为最后一道防线。准备期间编辑了工作项,Agent 会收到新内容;把它移出 Ready,就不会启动 Agent。

要同时启动多个工作项,先用 `Space` 标记再按 `s`,或给 `item start` 传入多个 key。这些 Agent 并行启动,类型相同;请使用 `worktree` 模式,避免它们同时修改同一份检出。每一项都必须处于 Ready 且依赖已完成,否则一个都不会启动,错误信息会列出所有不满足条件的项。开始启动后各项互不影响:失败的项留在 Ready,其余照常运行;TUI 会在状态栏列出失败项,CLI 则以非零状态退出。

Herdr 支持按类型设置原生 Agent 参数。在插件配置(`$HERDR_PLUGIN_CONFIG_DIR/config.toml`,通常为 `~/.config/herdr/plugins/config/maybewaityou.scrum/config.toml`)中按类型配置,即可让它们对每次启动生效,包括 TUI 的 `s` 流程:

```toml
default_agent_kind = "claude"
workspace_mode = "shared"   # shared | per-item | worktree
agent_language = "zh"       # 简报与 Agent 回复语言:en | zh | 任意语言名

[agent_args]
claude = ["--dangerously-skip-permissions"]
```

CLI 上的 `--agent-arg` 会覆盖本次启动的已配置列表。注意,像 `cc () { claude "$@" --dangerously-skip-permissions; }` 这样的 shell 函数并不是可执行文件,herdr 无法按名称启动它;`agent_args` 的等价配置才能让 `cc` 这类启动方式生效。

`agent_language` 控制所有面向 Agent 的任务简介(`item start`、`item review start` 与 finalize 门禁)的语言,并指示 Agent 用该语言进行过程说明、填写 `--note`、给出最终总结。`en`(默认)与 `zh` 使用内置本地化简报;其它任意非空值(例如 `"Japanese"`)保持英文简报并追加明确的输出语言指令。命令、代码、标识符与命令输出保持原样。它与 `[ui] locale` 相互独立——后者只本地化 TUI 界面。自定义 `[start] prompt_template` 仍以你的模板为准,但同样会追加该语言指令。

任务简介由模板生成。在 `[start]` 中设置内联文本或文件路径(二选一);未知占位符会原样保留,`doctor` 会列出它们:

```toml
[start]
# prompt_template = "Working on {key}: {title}\n\n{description}"
# prompt_template_file = "/absolute/path/to/brief.md"
```

可用占位符:`{key}`、`{title}`、`{kind}`、`{priority}`、`{points}`、`{repo_root}`、`{description}`、`{acceptance}`、`{rework_reasons}`(历次从 Review 退回的原因,没有退回过则为空,见「[返工](#返工rework)」)、`{definition_of_done}`、`{commit_instructions}`(`worktree` 模式下展开为提交步骤,`shared`/`per-item` 模式下为空),以及 `{report_instructions}`(报告完工或受阻的命令,见「[完工报告](#完工报告completion-report)」)。`worktree` 模式下的自定义简报若省略 `{commit_instructions}`,仍会自动追加提交步骤,避免 finalize 合并漏掉未提交的改动;任何简报省略 `{rework_reasons}` 或 `{report_instructions}` 时都会自动追加。未设置的字段渲染为 `(none)`。两者都未配置时使用内置模板。

任意工作项都可以作为另一个工作项的父项(不新增 `kind`)。`item new --parent KEY` 与 `item edit --parent KEY` / `--clear-parent` 设置或清除关联;自引用与循环会被拒绝。`item show --json` 返回 `"hierarchy": {"parent": "...", "children": [...]}`,TUI 详情面板会列出所选工作项的 `parent` / `children`。归档父项不会连带归档子项。

`item archive` 会软归档工作项:数据与事件历史都保留,但从列表、看板、站会和导出中隐藏。归档还会释放受管理的 Herdr 标签页/徽章并清除关联,避免 Agent 在后台继续运行而无人注意。归档已进入流程的项(Ready、In Progress、Blocked、Review)会打印警告,因为它会退出冲刺统计。`item unarchive` 让它重新可见。归档项仍可用 `item show` 查看、会被 `backup` 包含,但不会出现在 `item list --ready` 中。看板也可同样归档:归档看板不会参与仓库自动解析(需用 `--board <slug>` 或 `boards unarchive` 访问)。

<a id="dependencies"></a>
`item depend` 记录两个工作项之间的静态阻塞关系。只要还有阻塞项未 Done 或 Cancelled,把工作项移动到 In Progress 或启动它就会被拒绝;在 CLI 中可用 `--force` 绕过该保护。这样的工作项你仍然可以接受,[自动接受](#自动接受automatic-acceptance)则会留给你决定。`item list --ready` 列出阻塞项都已完成、可以开始的 Ready 项。自依赖、重复边和循环都会被拒绝。它与运行时的 `Blocked` 状态不同:依赖是规划关系,不是 Agent 或人工阻塞。`item show` 会输出 `blocked_by` 与 `blocks`;TUI 用 `⛓` 标记仍有未完成阻塞项的卡片,在详情面板列出两个方向,并在阻塞项未完成时拒绝 `m` 移动到 In Progress。

在 TUI 中,按 `a` 可以为选中的工作项做同样的事。清单列出看板里的其他工作项,显示编号、状态和标题:已经依赖的排在最前,其次是未完成的。输入文字按编号或标题过滤,用 ↑/↓ 选择,按 `Space` 添加或移除依赖,立即保存。会形成循环的选择会被拒绝,并说明是哪一项已经在等当前工作项。`Ctrl-U` 清空过滤,Enter 或 `Esc` 关闭清单。

`item transfer` 把工作项复制或移动到另一个看板。新工作项落在目标看板的产品 Backlog 中,保留 kind、标题、描述、验收标准、优先级、点数、标签、外部引用、截止日、估时与实际耗时。链接、事件、依赖、父子关系和冲刺归属**不会**被复制。`--copy` 保留源工作项;不带 `--copy` 时源工作项会被归档(历史保留)并记录 `moved_to_board` 事件。目标看板必须存在且未归档。

`--due` 接受 `YYYY-MM-DD`,解析失败会拒绝。`--estimate` / `--spent` 以分钟计;用 `--clear-due`、`--clear-estimate`、`--clear-spent` 清除。`item show` 会打印这三项。TUI 卡片用黄色标记逾期(`due YYYY-MM-DD · overdue`),详情面板也会显示;CLI 用 `item list --overdue` 过滤。Done 与 Cancelled 项不会显示为逾期。

`[ui] columns` 设置列的显示子集与顺序;未知或重复名称会被忽略,空列表恢复默认六列。`[keys]` 可覆盖单字符动作键。动作名:`new_item`、`edit`、`move`、`start`、`review`、`rework`、`diff`、`prompt`、`done`、`block`、`unblock`、`rename`、`link`、`unlink`、`focus`、`plan`、`archive`、`rank_up`、`rank_down`、`mark`、`filter`、`clear_filter`、`reload`、`help`、`quit`、`sprint_start`、`sprint_edit`、`sprint_close`、`sprint_history`、`sprint_review`、`retro`、`standup`、`planner`、`toggle_cancelled`、`toggle_archived`、`toggle_details`、`burndown`、`cfd`、`swimlane`、`your_turn`、`depend`、`follow_ups`、`boards`。已被其他动作占用的字符会被忽略;方向键、Enter、Esc、Ctrl-* 与详情滚动键保持固定。

看板打开时不显示详情面板,整个高度都留给各列。按 `i` 在各列下方显示选中工作项的详情,再按一次隐藏。设置 `[ui] details = true` 后,打开看板就显示。按键只影响当前打开的看板,不会改动配置文件。

页脚显示对选中工作项有用的按键,并以 `[keys]` 里的设置为准:Review 有 `D`、`w`、`v`、`d`,Agent 开始工作后有 `D`、`f`、`p`,Ready 有 `s`;有[工作项等你](#your-turn)时还有 `y`。窗口较窄时保留最有用的几个,`?` 和 `q` 一直都在;`?` 按 `[keys]` 的设置列出全部按键,窗口至少 116 列宽时分两栏;操作如果设成了按键发不出的字符(例如制表符),会标为`未绑定`。输入过滤文字时,或表单、其他浮层打开时,页脚改为显示这时可用的按键,结束或关闭的键一直都在。各列上方的那一行显示操作的结果,或某个按键为什么没有起作用,直到你按下一个键。表单或其他浮层打开期间,后台启动、合并等操作的结果会等浮层关闭后再显示。

`[ui] theme` 设置 TUI 的配色:

| 取值 | 配色 |
|---|---|
| `"default"` | Tokyo Night,按终端的背景使用深色或浅色 |
| `"dark"` | 固定使用深色 |
| `"light"` | 固定使用浅色 |
| `"mono"` | 只用终端自己定义的颜色 |

使用 `default` 时,看板在打开时向终端查询一次背景色;在 Herdr 窗格里,由 Herdr 转告你的终端的回答。约十分之一秒内没有回答就使用深色。如果浅色终端里因此显示成深色(例如连接较慢),请设置 `"light"`。更换终端背景或修改这项设置后,重新打开看板才会生效。未知名称按 `default` 处理。

`[ui] locale = "zh"` 会本地化 TUI 界面:标题栏、卡片、详情(包括看板自己写进历史的备注)、页脚、帮助、表单、所有弹窗(包括站会、冲刺评审和回顾)、规划器自带的提示,以及看板自己的所有状态消息,包括启动、审核、返工和验收被拒绝的原因。你和 Agent 写的内容保持原样。消息里引用的来自 store、service、Git 和 Herdr 的其他详细错误与警告仍为英文,和 CLI 一致;CLI 输出和写入 `docs/` 的文档也保持英文,便于 agent 解析。未知语言回退到英文。

TUI 默认启用鼠标:滚轮移动选择(或滚动弹窗),左键点选光标下的卡片。设置 `[ui] mouse = false` 可恢复终端的文本选择。`Ctrl-Z` 在状态未变化时撤销上一次**单项**移动(批量移动不参与撤销),并在工作项历史中记为 `move_undone` 事件。看板还会向 SQLite 查询其他进程(例如 CLI)是否写入过,写入后约 250ms 内自动刷新;刷新期间写入的变化会在这次刷新之后立即显示。`[ui] refresh_secs` 仍控制 Agent 状态的周期轮询(1–300 秒)。

<a id="marked-items"></a>
在 TUI 中,`Space` 标记/取消标记选中卡片(`✓`),标题栏显示标记数量,页脚显示可用于标记项的按键。有标记时按 `m` 打开批量移动选择器,只列出对**所有**标记项都合法的流转;批量里不提供阻塞(单项请用 `b` 填写原因)。`s` 会为每个标记项启动一个 Agent,而用 `m` 移动到 In Progress 只改状态。`A` 归档所有标记项并释放其托管标签页/徽章;在已归档卡片上按 `A` 则执行恢复。归档已进入流程的项(Ready、In Progress、Blocked、Review)前会弹确认,因为它们会退出冲刺统计。`P` 把所有标记项一起加入活跃冲刺;全部已在冲刺里时,一起移回 Backlog。已完成、已取消、已归档或已在冲刺里的项会跳过,提示会说明处理了几项、跳过了几项以及原因。和 `A` 一样,已进入流程的项要确认后才会移出冲刺。`Esc` 先清除标记,再清除过滤,每次只清除一样;两者都没有时才退出。

`item move --to STATUS --key KEY ...` 在同一个 SQLite 事务中移动多个工作项;只要有一个非法流转,整批都会回滚。`item rank` 在相同的状态 + 优先级组内排序(`--top` 或 `--after KEY`),TUI 的 `[` / `]` 做同样的事,但 Done 列除外:看板按完成时间排列它。`item list` 支持 `--kind`、`--label`(可重复,必须全部匹配)、`--priority`、`--text`(key、标题、描述、验收、外部引用、标签)与 `--limit`。

配置 `[backup] dir` 且间隔已到时,`sync`(含 `--watch`)与 TUI 启动会写入自动备份。文件名为 `board-<slug>-<YYYYMMDD-HHMMSS>.json`,格式与 `backup` 相同,并保留最新的 `keep` 份。升级 schema 之前的备份是另一种,见[退回旧版本](#退回旧版本)。

`sync` 会把 Agent 状态映射到已关联工作项:`working → In Progress`、`blocked → Blocked (by agent)`、`done`/`idle → Review`(idle 只有经过一小段宽限期后才算数,以免把 `start` 之后最初的 idle 状态误判为运行结束)。已关联工作项对应的 Agent 或窗格消失时,也会回到 Review。这两种情况都会标明没有[完工报告](#完工报告completion-report)。人工设置的阻塞不会被自动清除。**Done 必须从 Review 接受**,除非启用 [`[review] auto_done`](#自动接受automatic-acceptance),否则都由你来接受;TUI 的 `d` 键会打开确认对话框。

`item review start` 会为 Review 工作项启动一个独立的审核 Agent:它运行在单独的窗格(绝不会是实现 Agent),收到包含验收标准、检出路径与一次性 token 的只读任务简介,最后通过 `item review finish` 回写 `approved` 或 `rejected`。审核通过会在卡片上标记「Agent 已通过」,但默认仍停在 Review 等人工确认;只有启用 [`[review] auto_done`](#自动接受automatic-acceptance) 才会自动接受。驳回会把备注留在工作项上,同样停在 Review 由人决定下一步,可用 [`item rework`](#返工rework) 退回;[自动审核](#自动审核automatic-review)会自己请审核者,并自动退回被驳回的工作项。token 不会出现在 `--json` 或 `item review show` 中;工作项离开 Review 或审核 Agent 未给结论就退出时,待处理审核会自动取消。每轮审核只属于当次 Review 停留:离开 Review 后旧结论即被取代,因此返工后经 Ready/In Progress 再次进入 Review 时,不会在新审核开始前重新显示上一次的驳回结果;旧轮次仍保留在 `item review show` 的历史里。TUI 在 Review 卡片上按 `v` 可发起同样的审核;`[review] agent` 决定表单默认选中的 Agent(其次回退到 `default_agent_kind`,最后是 `claude`),仍可在下拉框中临时修改。

审核简报写明了什么情况才值得退回。有下面的问题时,审核者会驳回:

- 验收标准或完成定义在实际会遇到的情况下没有满足;
- 有会造成错误结果、崩溃、丢失数据或安全问题的缺陷;
- 改坏了原有的行为;
- 缺少证据,无法确认以上几点;
- `worktree` 模式下,实现依赖没有提交的改动。

其他的(罕见的组合、措辞、风格等)不影响通过。其中值得以后处理的,审核者记为[遗留事项](#遗留事项follow-up),由你决定要不要另开工作项;`item show` 和 TUI 详情会显示它们以及完整的备注。[完工报告](#完工报告completion-report)里写明的限制也用同一个门槛判断。[返工](#返工rework)之后的审核简报会列出上次接受以来历次退回的原因,包括你写的和自动审核给出的。审核者先核对这些原因是否已经解决;你提出的原因没有解决时,同样会驳回。

审核者逐条判断验收标准。其中每个 Markdown 列表项(`- ...`、`1. ...`,嵌套的也算)是一条;没有列表时整段算一条。审核简报给它们编号,`--criteria-json` 按编号(`index`)或原文(`text`)给出每一条的结论。只要有一条不满足或没有结论,就不能给出 `approved`,命令会报错且什么都不记录;这与 `[dod] enforce` 无关。`item show`(`--json` 中的 `criteria`)、TUI 详情与 Done 确认框以 `[x]` 满足、`[!]` 不满足、`[ ]` 未判断显示每一条,并附上审核者的备注。[返工](#返工rework)的原因里会预先列出不满足的条目。审核之后改过的条目算作未判断。无论结论如何,是否接受仍由你决定。Done 确认框放不下时用 `j` / `k` 滚动。

<a id="cancel-on-the-board"></a>
审核进行中时按 `v`,会显示审核者是谁、已经进行了多久;合并进行中时按 `d`,同样显示收尾 Agent 的情况。在弹窗里按 `f` 跳到那个 Agent,按 `c` 再按 `y` 确认后取消这次审核或合并,结果和 `item review cancel`、`item finalize cancel` 相同。工作项留在 Review,可以马上重新审核、接受或退回;自动审核不再处理它,由你决定下一步。弹窗打开期间已经结束的审核或合并不会被取消。

配置 `[finalize] agent` 后,接受 Review 工作项时不会立即移动,而是启动一个收尾 Agent。它在工作项的 worktree 里把启动时记录的基础分支合入工作项分支(由旧版本启动的工作项没有记录,使用现在启动会得到的分支)并运行测试,然后调用 `item finalize finish`。如果没有合入新提交,而且工作项的提交[已经通过](#passed-checks)完成定义的全部校验,就不再测试,因为要合并的正是这个提交。该命令用 `merge_args`(默认 `--no-ff`)把测试过的内容合并到基础分支,移除 Git worktree,清除工作项关联并 `Review → Done`,删除工作项的本地分支,最后关闭实现 agent 的 workspace/tab/pane。

基础分支只在这个命令里推进,而且是在测试之后:

- 测试失败,或 worktree 里还有未提交的改动或未跟踪的文件时,基础分支不变。工作项留在 Review,`finalize failed` 事件会记录原因,工作区保持打开。自动接受的工作项必须改代码时,会[退回给它的 Agent](#unmerged)。
- Agent 合入基础分支之后,基础分支又有了新提交(例如另一个工作项刚被接受)时,`finish` 不做任何改动,并要求 Agent 重新合并和测试。
- 停在基础分支上的检出(通常是主检出)会快进。如果会覆盖未提交或被忽略的文件,就什么都不推进:文件保持原样,收尾记为失败。停在其他分支上的检出不受影响。

<a id="finalizer-stopped"></a>
收尾 Agent 也可能没有记录结果就停下,因为它有问题要问,或者忘了记录。这时卡片显示「⚠ 需要你处理」,不再显示 `finalizing`;详情和 `item show` 说明是哪个收尾 Agent;`notifications.enabled` 开启时[通知你一次](#通知)。工作项是你接受的还是由 [`auto_done`](#自动接受automatic-acceptance) 接受的,没有区别。你可以:

- 到它的标签页里答复(按 `f` 跳过去)。它继续工作后,卡片又显示 `finalizing`,之后给出的结果照样有效。如果它再次停下,会再通知你一次。
- 不等它,直接重新接受、退回或重新请人审核,不必先运行 `item finalize cancel`。原来那次合并随即取消,迟到的结果不再起作用。

刚拿到任务简报的收尾 Agent 有 20 秒的时间开始工作。

只有当工作项分支仍然是测试并合并过的那个提交时,才会删除它,与主检出停在哪个分支无关。如果分支又有了新提交,或者在别的 worktree 里检出,就保留分支,`finish` 给出警告,工作项照样进入 Done。没有经过合并就进入 Done 的工作项(用了 `--force`,或看板没有配置收尾 Agent)保留分支。重新打开分支已删除的工作项时,下一次启动会从当前的基础分支切出新分支。

`merge_args` 不影响冲突的解决方式,因为冲突由 Agent 事先在工作项分支上解决。`--squash` 和 `--no-commit` 不可用:工作项分支必须真正合并。

`item move ... done --force` 可跳过门禁;门禁启用时批量 Done 会被拒绝。TUI 的 `d` 确认走同一后台流程,卡片显示 `finalizing` / `finalize failed` /「⚠ 需要你处理」。各种任务简介里,`herdr-scrum` 能找到当前运行的版本时只写命令名,否则写完整路径。

### 看板级设置

所有看板共用一个配置文件,但各仓库的分支和习惯不同。`[boards.<slug>]` 只修改一个看板的设置(`herdr-scrum boards` 会列出 slug):

```toml
[boards.my-repo]
workspace_mode = "worktree"

[boards.my-repo.worktree]
base_branch = "develop"
setup = "pnpm install"

[boards.my-repo.review]
agent = "codex"

[boards.my-repo.finalize]
agent = ""           # 这个看板接受后直接 Done,不启动收尾 Agent
```

- `worktree`、`review`、`finalize` 和 `facilitator` 按字段合并:看板没写的字段沿用全局设置。`dod` 和 `dor` 则整节替换全局设置。
- 空字符串表示回到默认值,而不是沿用全局值:`finalize` 里写 `agent = ""` 会关闭门禁,`worktree` 里写 `setup = ""` 会关闭 setup,`base_branch = ""` 表示启动工作项时主检出所在的分支。
- `base_branch` 原来在 `[finalize]` 里,旧写法在全局和看板里都仍然有效。两节都写时以 `[worktree]` 为准;看板的设置始终优先于全局设置。
- 覆盖的 slug 不对应任何看板时,`doctor` 会给出警告。

### Agent 启动时要你确认

Agent 接手工作之前,可能先有自己的问题要问。例如 Codex 第一次在某个仓库里运行时,会问你是否信任这个目录。这只能由你回答:此时不会发送任务简报,看板会停下并说明,例如:

> S-1 needs you: the Reviewer codex is Waiting for Approval in ~/work/demo; answer it (`f` on the board), then start the review again (`v`)

1. 在工作项上按 `f`,或运行 `herdr-scrum item focus S-1`,跳到这个 Agent(它的标签页一直开着),在那里回答。
2. 按提示里的键重新启动。原来的标签页随即关闭,新启动的 Agent 会收到任务简报:

| 谁在问 | 工作项停在 | 重新启动 |
|---|---|---|
| 审核者,包括[自动审核](#自动审核automatic-review)请的 | Review | `v`,或 `item review start S-1` |
| 你启动的工作项的实现 Agent | Ready | `s`,或 `item start S-1` |
| [返工](#返工rework)时新启动的实现 Agent | Review | `w`,或 `item rework S-1 "原因"` |
| 收尾 Agent(Finalizer) | Review | `d`,或 `item move S-1 done` |

Codex 的回答对整个仓库有效,包括所有工作项的 worktree,所以每个仓库只会遇到一次。工作项历史里保留这条说明。只有像自动审核那样,不是你当场要求启动 Agent 时,才会[通知](#通知)你;否则命令或看板会直接显示。

为了发现这类问题,每次启动都会在发送简报前多观察新 Agent 五秒。因为其他原因没能启动时,提示会说明原因,标签页也会关闭。

### 完工报告(Completion Report)

Agent 停下不等于完工:它可能只是在提问。因此任务简报要求它明确报告,最后一步是运行:

```bash
herdr-scrum --board my-repo item move S-12 review --summary "加了重试;测试通过"
```

这条命令把工作项移到 Review 并保存总结(较长时用 `--summary-file FILE`,`-` 表示标准输入)。`item show`、TUI 详情和审核简报都会显示这份报告。Agent 受阻时,先运行 `item block S-12 --reason "..."` 再提问,得到答复后运行 `item unblock S-12`。简报里的命令写明了看板,并指向生成简报的那个版本。

没有报告就停下的工作项仍会进入 Review,以免无人注意,但会被标明:卡片上显示 `⚠ no report`(中文界面为 `⚠ 未报告完工`),详情、Done 确认框、`item show`、审核简报和通知里也有说明。如果 Agent 只是有问题,答复它即可;它在 Review 中也能补交报告,标记随之消失。工作项回到 In Progress 后,旧报告只保留在历史里。

### 遗留事项(Follow-up)

审核者和实现 Agent 常会发现一些值得以后处理、但不妨碍这次验收的内容:一条建议,或者方案的某个限制。它们把每一条记为遗留事项:

```bash
# 随完工报告一起
herdr-scrum --board my-repo item move S-12 review --summary "加了重试;测试通过" \
  --follow-up "超过 1 GB 的上传很慢" --follow-up "重试次数没有上限"
# 审核通过时;驳回时不能用
herdr-scrum --board my-repo item review finish S-12 --verdict approved --token <token> \
  --follow-up "README 里没有写 --retry"
```

内置的任务简报说明了什么时候该用。工作项上已有的内容不会重复记录,即使你已经处理过。

`item show`、TUI 详情和 Sprint Review 会显示它们、来自谁、处理结果如何。怎么处理只由你决定,程序不会自动创建工作项:

- TUI 中按 `O` 列出整个看板上未处理的遗留事项,最早的在最前。`n` 把选中的一条转为 Product Backlog 里的工作项,`x` 标记为不处理,`a` 连同已处理的一起显示。
- 命令行中,`follow-up list` 列出它们和编号(`--all`、`--item S-12`),`follow-up file 3` 和 `follow-up dismiss 3` 分别相当于 `n` 和 `x`。

新工作项的类型是 task,带有标签 `follow-up`,描述里写明来源。两个工作项会互相指向对方,一条遗留事项只能转一次。标记为不处理的以后仍然可以转为工作项。没有任何工作在等遗留事项,所以它不算轮到你,也不会通知你。

### 查看改动

在 TUI 中按 `D` 查看工作项改了什么,接受之前先看一眼。看板不自带 diff 查看器,而是在盖住看板的 Herdr 窗格里运行你配置的命令,工作目录是工作项的 worktree。命令结束后回到看板。

```toml
[ui]
diff_command = "git diff {base}...{branch}"   # 默认值
```

| 占位符 | 值 |
|---|---|
| `{base}` | 工作项的基础分支 |
| `{branch}` | 工作项的分支 |
| `{worktree}` | 工作项 worktree 的路径 |
| `{key}` | 工作项的 key,例如 `S-12` |
| `{board}` | 看板的 slug,用于 `herdr-scrum --board` |

- 命令由 `sh` 运行。值在需要时会自动加引号,不要自己再加。
- 默认命令显示接受后会合并的内容,因此不包含未提交的改动。
- 只有以 `worktree` 模式启动的工作项才有可以比较的分支。worktree 移除后,不含 `{worktree}` 的命令仍然可用,改在主检出中运行。对于 Done 工作项,如果你的命令需要 worktree,`D` 会改用默认命令。
- 对于由收尾 Agent 合并的 Done 工作项,`{base}` 和 `{branch}` 是那次合并的两个父提交,因此默认命令显示合并带进来的改动;分支本身这时已经删除。如果 `[finalize] merge_args` 让合并变成了快进,就没有合并提交可以依据,`D` 会提示这一点。
- 命令失败,或在两秒内结束时(diff 不满一屏时分页器会直接退出),窗格会等你按 Enter 再关闭。

想逐行写评论,并把评论作为 Rework 退回,可以使用 [`plannotator-tui`](https://github.com/plannotator/plannotator-tui):

```toml
[ui]
diff_command = '''
notes=$(mktemp) &&
PLANNOTATOR_TUI_DELIVER_CMD="sed '/^Treat the findings above/,\$d' >> $notes" \
  plannotator-tui review {worktree} --base {base} &&
if [ -s "$notes" ]; then
  herdr-scrum --board {board} item rework {key} --from-file - < "$notes"
fi
'''
```

写好评论后按 `E` 发送。按 `q` 退出后,`item rework` 会把工作项连同全部评论退回给它的 Agent;没有评论就什么也不做。`plannotator-tui` 会在末尾附加一段说明,要求 Agent 先不要改代码,所以这里用 `sed` 去掉它。窗格要能在 Herdr 服务端的 `PATH` 中找到这两个程序;`herdr-scrum` 的链接方法见[安装](#安装)。

### 返工(Rework)

`item rework KEY "原因"` 一步把工作项从 Review 退回:移动到 In Progress、把原因告诉实现 Agent,并把完整原因作为 `rework_requested` 事件写入历史。`--from-file FILE` 从文件读取原因,`-` 表示标准输入。

- 工作项的 Agent 还在运行时,直接把原因发给它。
- Agent 已退出时,在原来工作的地方启动新 Agent;`worktree` 模式下就是同一个 worktree。它的任务简报附上历次退回原因。`--agent` 与 `--agent-arg` 的用法与 `item start` 相同。
- Agent 停在审批或提问上(Waiting for Approval)时什么都不做:请先处理它,再重新退回。另起一个 Agent 会同时改动相同的文件。

[自动审核](#自动审核automatic-review)也这样退回工作项,历史中记为 `auto_rework_requested` 事件。因为[合并失败](#unmerged)而退回时,事件和发给 Agent 的消息都会写明。

还有待处理的审核([自动审核](#自动审核automatic-review)因为没有结论而停下时除外)或 finalize([收尾 Agent 没有结果就停下](#finalizer-stopped)时除外)、原因无法送达,或新 Agent 没能启动时,工作项也会留在 Review。未完成的依赖会像阻止启动一样阻止返工,在 CLI 中可用 `--force` 跳过该检查。

在 TUI 中,对 Review 工作项按 `w` 会打开预填了原因的表单:审核者的意见和未满足的完成定义条目、没有通过的校验,或者合并失败的原因,以最晚的为准。直接输入可在末尾补充,按 Enter 在 `$EDITOR` 中编辑,再按 Tab 和 Enter 发送。发送失败时,下次按 `w` 会恢复你写的内容。用 `m` 移动到 In Progress 仍然只改状态。

### 完成定义(Definition of Done)

完成定义(DoD)是每个 Done 工作项都必须满足的质量标准:它会写进实现 Agent 的任务简报,由审核 Agent 逐条判断,并由 Review → Done 门禁校验。

```toml
[dod]
items = [
  { text = "单元测试通过", check = "cargo test" },
  { text = "无 clippy 警告", check = "cargo clippy -- -D warnings" },
  { text = "CHANGELOG 已更新" },
]
enforce = "warn"     # off | warn(默认)| block
# timeout_secs = 600 # 每条校验命令的超时

# 看板级覆盖(替换全局 DoD):
[boards.my-repo.dod]
items = [{ text = "文档可构建", check = "mdbook build" }]
enforce = "block"
```

- 内置任务简报(en/zh)通过 `{definition_of_done}` 占位符包含清单;自定义 `[start]` 模板省略该占位符时会自动追加。
- 审核简报要求审核 Agent 用 `item review finish ... --dod-json '[{"text":"单元测试通过","met":true}]'` 逐条给出结论(按 `text` 或从 1 开始的 `index` 匹配)。`enforce` 不为 `off` 时,通过结论必须覆盖所有条目且不能通过未满足的条目(`block` 拒绝记录,`warn` 记录并警告)。校验[已经通过](#passed-checks)的条目可以不写。
- 接受 Review → Done(CLI `item move`、批量移动、TUI `d` 对话框、`review.auto_done`)时,会在工作项的检出中运行带 `check` 的条目(worktree 模式下在该 worktree 内,否则在看板仓库)。校验失败或审核者标记未满足的条目视为失败:`warn` 打印后仍移动,`block` 拒绝移动。在 CLI 中可用 `--force` 跳过门禁并记录 `dod_bypassed` 事件;每次校验连同它对应的提交记录为 `dod_checked` 事件。
- 你的 shell 能找到的程序,校验也能找到,从 Herdr 里的看板运行时也一样,见[用哪个 `PATH`](#path-of-setup-and-checks)。
- 在检出当前的提交上已经通过的校验不会重复运行。前提是检出没有未提交的改动(包括未跟踪的文件);命令改了就算另一条校验。
- <a id="passed-checks"></a>`worktree` 模式下,工作项的提交通过了全部校验之后,审核者和收尾 Agent 也不再重复运行。审核简报会列出这些结果,并请审核者把时间用在读代码、运行与验收标准有关的测试和实际试用上。审核者没有写到的条目按校验结果补上,在 `--json` 中带有 `checked_commit`;它写了不满足时以它为准。合并带来新提交时,收尾 Agent 仍然要测试。
- `item show`(`--json` 中的 `"dod"`)、TUI 详情面板与 Done 确认框以 `[x]` 满足、`[!]` 失败、`[ ]` 未验证显示每一条。`item show` 和详情还会显示失败校验的命令与输出结尾。
- `doctor` 会报告空条目、重复条目,以及 `block` 却没有任何校验命令。

启用 DoD 校验时 TUI 会拒绝批量 Done,确保校验总是在后台逐个运行。

#### 自动审核(Automatic Review)

在 `[review]` 里设置 `auto = true`(只对一个看板启用时写在 `[boards.<slug>.review]` 里),工作项从报告完工到等你接受之间就不用你操心。工作项移到 Review 时,不管是 Agent 提交[完工报告](#完工报告completion-report)还是你自己移动,都会依次:

1. 在 Herdr 里单独的标签页中运行完成定义的校验,你可以看着它们跑。没有校验命令或 `enforce = "off"` 时跳过这一步。
2. 请审核者(`[review] agent`)审核,与 `item review start` 相同。有校验失败时,`enforce = "warn"` 把结果写进审核简报,由审核者判断;`block` 不经审核直接退回。
3. 审核通过后,工作项留在 Review 等你接受,值得以后处理的问题记为[遗留事项](#遗留事项follow-up);开启 `auto_done` 时则[自动接受](#自动接受automatic-acceptance)。审核驳回时,工作项带着审核者的备注退回[返工](#返工rework),下次报告完工时从头再来。

需要你处理时,它会停下,把工作项留在 Review。卡片显示「⚠ 需要你处理」,`item show` 和详情顶部说明原因;`notifications.enabled` 开启时[通知你一次](#通知)。这些情况会停下:

- 没有通过,或者[不改代码就无法合并](#unmerged),而且已经连续自动退回了 `max_rework` 次(默认 2;0 表示从不自动退回)。你自己用 `item rework` 退回之后重新计数。
- 返工后没有新提交就又报告完工。同样的内容不会再审一次。`worktree` 以外的模式不要求 Agent 提交,所以那里有未提交的改动也算新内容。
- 审核者没有给出结论就退出或停下。不会另请一个,也不算一次返工。如果它只是有问题要问,回答它即可:之后给出的结论仍然有效。你也可以不等它,直接退回、接受或重新请人审核:原来那轮审核随即取消,迟到的结论不再起作用。
- 校验被中断、审核者启动不了,或工作项退不回去,例如它的 Agent 正在等待审批(Waiting for Approval)。
- 审核者[启动时要你确认](#agent-启动时要你确认)。这时卡片会直接说明:「⚠ codex 在 demo 等你确认：先按 f，再按 v」。

其他细节:

- Agent 没有报告、只是停下的工作项不会自动处理,因为它可能只是有问题要问。
- Agent 或审核者所在的沙箱可能访问不到 Herdr。这时由下一次同步接着做,事件钩子、TUI 和 `sync` 都会同步。
- 标签页用完自动关闭;有校验失败或其他步骤出错的会一直开着,直到工作项离开 Review 或重新报告完工。
- 校验正在运行的工作项不能接受,除非在 CLI 中加 `--force`。标签页在校验结束前被关掉时,卡片显示「校验被中断」。
- 你自己用 `item review start` 请的审核者驳回后,由你决定下一步。
- 同时开启 `auto_done` 时,审核通过的工作项也不用等你,见[自动接受](#自动接受automatic-acceptance)。

`item check S-1` 在你自己的终端里运行校验,`auto` 没开也能用,有校验失败时以错误退出。结果不会触发后续动作;只有自动审核还在等校验结果时,它才会用你这次的结果继续。

#### 自动接受(Automatic Acceptance)

在 `[review]` 里设置 `auto_done = true` 后,审核者通过的工作项会自动接受,和你按 `d` 一样:检查完成定义,配置了 `[finalize] agent` 时由收尾 Agent 测试并合并。再加上 `auto = true`,从 Agent 报告完工到 Done 都不需要你操作:

```toml
[review]
auto = true
auto_done = true

[finalize]
agent = "claude"

[boards.my-repo.review]     # 这个看板仍由你接受
auto_done = false
```

这意味着没有人看过的改动也会进入基础分支;理由和代价见 [ADR 0003](docs/adr/0003-an-approval-can-accept-and-merge.md)。推送和启动下一个工作项仍由你来做。`doctor` 会列出哪些看板开启了它。

- 只接受审核过的内容。审核之后有新提交,或检出里有未提交的改动时,工作项留下来等你;收尾 Agent 也只能添加与基础分支的合并提交。`shared` 和 `per-item` 模式下工作项共用一个检出,其他工作项未提交的改动也算在内;`worktree` 模式没有这个问题。新文件也算改动,不管 `status.showUntrackedFiles` 怎么设置。仓库还没有任何提交时,工作项总是留下来等你。
- 工作项依赖的其他工作项还没有完成时,它也留下来等你。按 `d` 不检查这一点,要不要先接受它由你决定。
- <a id="unmerged"></a>不改工作项的代码就无法合并时,它会自动退回给原来的 Agent [返工](#返工rework),原因就是收尾 Agent 的备注。这包括两种情况:和基础分支合在一起后测试不通过,或者冲突的解决方式不明确。Agent 先把基础分支合入工作项的分支,再解决问题;报告完工后照常校验、审核、自动接受和合并。这需要 `auto = true`,并且和审核驳回共用 `max_rework` 的次数。
- 不能接受、因为其他原因(例如没有权限)合并失败,或收尾 Agent [没有结果就停下](#finalizer-stopped)时,工作项留在 Review,并[通知你一次](#通知),说明原因。它不会重试,由你用 `d`、`w` 或重新审核继续。
- 你的操作优先。在自动接受之前,你可以自己接受或退回,也可以用 `item review cancel` 让它留在 Review。收尾 Agent 启动之后,这个命令会报错,要用 `item finalize cancel` 阻止合并。合并失败后,在工作项退回给 Agent 之前,你同样可以这样做。`auto` 开启时,再次报告完工会重新审核。
- 开启 `auto_done` 之前就已通过的工作项,仍由你接受。
- `auto` 关闭时,它对你用 `v` 或 `item review start` 发起的审核生效。
- 和其他步骤一样,它在 Herdr 标签页里运行。审核者的沙箱访问不到 Herdr 时,由下一次同步打开标签页。
- 历史(`auto_accepted`)、`item show` 和详情会写明工作项是自动接受的,以及审核通过的是哪个提交。

### 冲刺时间盒、范围与流动

- **取消冲刺**:`sprint cancel --reason "..."` 在冲刺目标失效时提前结束当前冲刺。未完成项回到 Backlog(记录 `sprint_cancelled` 事件),已完成项保留在该冲刺中;被取消的冲刺不记录速率,预测与 `report velocity` 都会忽略它。
- **范围变更**:加入或移出冲刺会记录 `added_to_sprint` / `removed_from_sprint` 事件。关闭冲刺时会冻结第一天之后新增或移出的点数(`scope_added_points`、`scope_removed_points`);`sprint close` 会打印它们,`report velocity` 在 *Committed*(最终范围)旁增加 *Scope change* 列。燃尽报告增加范围列与燃起图(`report burndown`;TUI 的 `B` 图表增加范围线),避免把新增工作误读为交付变慢。
- **时间盒**:超过结束日期的活跃冲刺会在 TUI 标题栏(`已超期 N 天 · 按 X 关闭`)与 `sync` 中提示(`sync --watch` 每小时重复一次;后台定时任务写入它的日志)。[Facilitator](#facilitator推动者) 每天通知你一次。配置

  ```toml
  [sprint]
  auto_close = true      # 由 sync / TUI 自动关闭超期冲刺
  # forecast_sprints = 3 # 预测时平均的已关闭冲刺数
  ```

  后会直接自动关闭超期冲刺。
- **预测**:`sprint start` 会打印最近已关闭冲刺的平均速率并建议作为容量(`--json` → `forecast`);冲刺规划器也会按此规模给出计划。
- **WIP 老化**:`report aging [--hours 48] [--stale]` 按在当前状态停留的时长列出 In Progress、Blocked 与 Review 中的工作项。
- **障碍日志**:`report impediments [--sprint NAME]` 把每次阻塞与解除配对:原因、由谁提出(人/Agent)、持续时长与解决说明。`standup` 会显示每个未解除阻塞的原因与时长,`retro write` 会增加本冲刺的 *Impediments* 小节。

### Facilitator(推动者)

Facilitator 在后台代行 Scrum Master 的推动工作:没人盯着看板时,
卡住的 Agent、当天的进展和该开的 Scrum 事件也不会被漏掉。它只通知人并记录自己的事件,
目前不给 Agent 发消息,并且从不改变工作项的状态、顺序、点数或冲刺范围
([ADR 0001](docs/adr/0001-facilitator-never-decides.md);术语见
[`GLOSSARY.md`](GLOSSARY.md))。默认关闭:

```toml
[facilitator]
enabled = true
standup_at = "09:00"         # 本机时区;"off" 关闭站会摘要
approval_after_mins = 10     # Waiting for Approval 多久后升级
impediment_after_hours = 4   # Impediment 多久后升级

# 每项设置都可按看板覆盖,未写的字段沿用全局值。
[boards.my-repo.facilitator]
standup_at = "off"
```

它是每次同步的最后一步,所以需要有东西定期同步:用 `herdr-scrum watch install` 安装
[后台定时任务](#后台定时任务)即可。`sync --watch` 运行期间也会运行它,单次 `sync` 则运行一次。
它们可以同时运行,不会重复提醒。如果某个看板开启了 Facilitator,却既没有定时任务也没有
`sync --watch` 在运行它,`doctor` 会给出警告。

不管 `[notifications] enabled` 是否开启,它都会发出自己的[通知](#通知)。

- **Escalation(障碍升级)**:Agent 处于 Waiting for Approval 满 10 分钟时升级,每段等待只通知一次
  (Agent 恢复后重新计时)。它可以是 Developer Agent(工作项这时是 Blocked),也可以是审核者或
  Finalizer(工作项一直在 Review)。Impediment(`item block --reason`)满 4 小时升级,此后每 24 小时
  最多一次。每次升级记为 `escalated` 工作项事件,`report impediments` 与 `retro write` 会统计。
- **每日站会**:到 `standup_at` 后发一条围绕 Sprint Goal 的摘要通知(目标项完成数、未完成目标项、
  进行中 / 审核中 / 阻塞数)。错过时间点(如机器睡眠)则当天下一次轮询补发;每天最多一次,
  无活跃冲刺时不发。不落盘,全文用 `herdr-scrum standup` 查看。
- **事件节奏**:活跃冲刺最后一天的前一天提醒(错过则在最后一天提醒)。过了最后一天,每天提醒一次,
  直到你关闭或取消这个冲刺;设置了 `[sprint] auto_close = true` 时由同步关闭它,不提醒。冲刺关闭后第二天起,
  每天提醒尚未举行的 Sprint Review(`sprint review`)与 Retrospective(`retro write`);
  取消的冲刺只提醒 Retro;下一个冲刺开始后不再提醒,也不阻止开新冲刺。无活跃冲刺时每天提醒一次。
  无活跃冲刺时的提醒仅发给近 7 天内有过工作项活动的看板。

无论用 CLI 还是 TUI,写入 Sprint Review 或 Retrospective 的文档时,都会在冲刺上记录举行时间
(`review_held_at`、`retro_held_at`)。只输出或只起草不算举行;文档已存在而没有写入也不算,
除非你在 TUI 中选择保留它。哪些提醒已发送记录在单独的表中,不进备份。`doctor` 会校验 `[facilitator]`。

### 通知

桌面通知表示:没有你,工作项就无法继续。Agent 或自动审核会接着处理的事(例如报告完工后自动开始审核)不通知,你自己做的事也不通知。看板的标题栏始终显示[有几项在等你](#your-turn)。通知由两个开关控制:

| 通知什么 | 由哪个开关控制 |
|---|---|
| 工作项审核通过,等你接受(由 `auto_done` 接受时不通知) | `[notifications] enabled` |
| Agent 报告完工(接下来由自动审核处理时不通知) | `[notifications] enabled` |
| Agent 没有报告就停下,或运行了 `item block` | `[notifications] enabled` |
| 自动审核停下,例如返工次数已用完 | `[notifications] enabled` |
| 你自己发起的审核被驳回,或没有结论就结束 | `[notifications] enabled` |
| 接受后合并失败([自动退回给 Agent](#unmerged) 时不通知),或[自动接受](#自动接受automatic-acceptance)没能接受审核通过的工作项 | `[notifications] enabled` |
| 收尾 Agent [没有结果就停下](#finalizer-stopped) | `[notifications] enabled` |
| Agent、审核者或 Finalizer 处于 Waiting for Approval 太久 | `[facilitator] enabled` |
| Impediment 持续太久、该开 Scrum 事件或每日站会、冲刺超期 | `[facilitator] enabled` |

- 两个开关默认都关闭。`[facilitator]` 可以按看板设置,并且需要[有东西定期同步](#facilitator推动者)。
- 看板没有开启 Facilitator 时,Developer Agent 一进入 Waiting for Approval,`[notifications] enabled` 就会通知你;审核者和 Finalizer 的则没有人通知。
- 同一件事只通知一次,不管最先发现它的是事件钩子、后台定时任务、TUI 还是 `sync`,也不管在哪个 Herdr 会话里。Agent 的沙箱不让它的命令发通知时,由下一次同步发出。
- `sync --notify` 相当于只对这一次 `sync` 设置 `[notifications] enabled = true`。
- 超过一天的事不再通知。
- 通知标题为 `herdr-scrum · <看板>`,用 `[notifications] command` 发送;没有设置时,macOS 使用 `osascript`,Linux 使用 `notify-send`。发送失败时只有一条警告,其他事情照常进行。

### 后台定时任务

```bash
herdr-scrum watch install
```

安装后,launchd(macOS)或 systemd 用户定时器(Linux)每分钟启动一个很快结束的进程,以后每次登录也一样。它像 `sync --all-boards` 那样同步所有看板(包括自动备份),并在开启了 Facilitator 的看板上运行它。每次都会重新读取配置,所以改动马上生效。

- 只需安装一次。插件更新后,它会改用新版本。
- `watch status` 显示它是否正常、上次什么时候运行、输出在哪里:macOS 是日志文件,Linux 是 journal。如果它不正常,`watch status` 和 `doctor` 会说明原因。
- Herdr 没有运行时,它什么都不做。这期间到点的站会摘要会在当天晚些时候补发。
- 它只询问一个 Herdr 会话:你在哪个会话里安装,就是哪个;在 Herdr 之外安装、又没有设置 `HERDR_SESSION` 时是默认会话。Facilitator 会检查所有会话的工作项。
- 它按安装时那个 shell 的 `PATH` 查找 `herdr`、`git` 和你的通知命令。如果其中之一换了位置,重新运行 `watch install`。
- 在 Linux 上,用户定时器只在你登录期间运行;用 `loginctl enable-linger` 可以让它一直运行。

### 产品目标(Product Goal)

每个看板可以有一个生效中的产品目标,作为 Backlog 排序的长期方向:

```bash
herdr-scrum boards goal set "最快地审阅 Agent 的工作"
herdr-scrum boards goal show            # 当前目标与历史(--json)
herdr-scrum boards goal achieve --note "v1 已发布"   # 或:abandon
```

只有在当前目标被标记为达成或放弃后才能设置新目标;已结束的目标作为历史保留(也包含在备份中)。放得下时,TUI 标题栏显示当前目标(`◆`);冲刺规划器会被要求服务于它,`sprint review` 报告也会列出。

### 就绪定义(Definition of Ready)与 Backlog 细化

```toml
[dor]
require_acceptance = true
require_points = true
# require_description = true
# require_dependencies_done = true   # 所有依赖已 Done/Cancelled
# max_points = 8                     # 更大的项必须先拆分
enforce = "warn"                     # off | warn(默认)| block
```

未配置时没有任何规则(`[boards.<slug>.dor]` 可按看板覆盖)。不满足规则的 Backlog/Ready 项在 TUI 卡片上显示 `⚠ not ready`,详情面板列出缺失项;`item show`(`--json` 中的 `"dor"`)会报告,`item list --not-ready` 可列出它们。Backlog → Ready 时按 `enforce` 警告或拒绝;在 CLI 中可用 `--force` 绕过并记录 `dor_bypassed` 事件。

`item refine KEY` 调用冲刺规划器的无头后端(只读),补全验收标准、估点,并在工作项过大时给出拆分方案。它会先展示建议并在写入前询问(`--apply` 直接写入;`--json` 输出供审阅)。采纳后验收标准与点数会替换原值,建议的描述只在原描述为空时填入,拆出的子项以该项为 `parent` 创建在 Backlog 中。`--from FILE` 可直接应用手写的细化 JSON,不调用规划器。

`item estimate KEY [--runs 3]` 让多个相互独立的规划器会话给出斐波那契估点,展示每个结果、范围与中位数,并在分歧超过一个台阶时提示。它从不写入点数;由你用 `item edit KEY --points N` 决定。

### 冲刺目标(Sprint Goal)

用 `item new --goal-item` 或 `item edit KEY --goal-item` / `--no-goal-item` 标记直接服务于冲刺目标的工作项(规划器的 JSON 计划支持同名字段 `goal_item`),卡片上显示 `◎`。

- `standup` 以「Sprint Goal progress」开头:目标项完成数 / 总数,以及未完成的目标项(阻塞的排在最前)。
- `sprint close --goal-met yes|partial|no [--goal-note "..."]` 记录目标达成情况。TUI 的 `X` 对话框会根据目标项进度预填,按 `g` 切换。关闭时会把目标项进度冻结在冲刺上(未完成项回到 Backlog 之前)。
- `report velocity` 增加「Goal」列与目标达成率;`retro write` 写入目标达成结论与目标项进度。

Agent 的状态一变就会进入看板,不管看板是否打开:Herdr 会在这时运行插件的事件钩子。与任何看板都无关的 Agent 不会产生写入。如果 Agent 在宽限期内变为 idle,钩子会等宽限期结束再处理。正在工作的 Agent 的窗格被关闭时,Herdr 不会报告状态变化,要到下一次 sync 或 TUI 刷新才会发现。

用 `item move KEY in-progress`、`item unblock` 或 `item rework` 把工作项交回给它的 Agent 后,工作项会留在 In Progress,直到 Agent 处理过它并停下,即使 Agent 在交回之前就已经停下。如果 Agent 这时正在等待审批(Waiting for Approval),工作项会变为 Blocked,命令也会说明。

不由 Agent 触发的事需要定期同步:Facilitator 和自动备份。[后台定时任务](#后台定时任务)每分钟做一次。`sync --watch` 在运行期间按你选的间隔做(默认 10 秒;`--interval 5s`、`1m`、`1h`),并显示发生了什么:它会报告上次轮询之后由 Agent 引起的所有变化,包括钩子或 TUI 抢先写入的。

同步只判断它所在 Herdr 会话里的 Agent。如果工作项的 Agent 是在另一个会话里启动的,工作项和它的自动审核会保持原样,直到那个会话里有同步运行。Reviewer 和 Finalizer 也一样,它们可以和工作项的 Agent 不在同一个会话里:你在哪个会话里启动,它们就属于哪个会话。看板会显示所有工作项的状态。

每个会话都从 1 开始给工作区、标签页和窗格编号,所以工作项在另一个会话里的东西不会被碰:在这里完成、取消、归档、转移工作项,取消它的关联,或关闭它所在的冲刺时,它的标签页保持打开,也不写徽章,并有一行提示(例如 `the tab of S-1 stays open in the Herdr session work`)说明要到哪个会话里关闭。自动审核接受或退回这样的工作项时,这行提示写在它的标签页里,也作为 `tab_left_open` 事件留在工作项的历史和详情里。`item prompt` 和 `item focus` 只说明在哪个会话。`item start` 和 `item rework` 会在当前会话里启动新的 Agent,工作项从此属于当前会话;原来的 Agent 会继续运行,直到你停止它。`shared` 模式下,看板在每个会话里各有一个工作区。

在 Herdr 之外启动或关联的工作项,属于 `herdr` 命令在那里使用的会话:默认会话,或 `HERDR_SESSION` 指定的会话。

设置 `notifications.enabled = true` 后,工作项轮到你处理时会发送桌面通知,见[通知](#通知)。

```toml
[wip_limits]
in_progress = 3
review = 5

[ui]
refresh_secs = 10   # 1..=300
mouse = true
theme = "default"   # 随终端背景;或 "dark"、"light"、"mono"
locale = "en"       # 或 "zh"
columns = ["backlog", "ready", "in-progress", "blocked", "review", "done"]
details = false     # true:打开看板就显示详情面板
diff_command = "git diff {base}...{branch}"   # 见「查看改动」

[keys]
your_turn = "y"
boards = "o"
follow_ups = "O"
new_item = "n"
move = "m"
start = "s"
review = "v"
done = "d"
filter = "/"
reload = "r"
help = "?"
quit = "q"

[backup]
dir = "/path/to/backups"   # 省略则关闭自动备份
interval_hours = 24        # 1..=720
keep = 7                   # 1..=100

[notifications]
enabled = true
# 可选:以 `<command> <title> <body>` 调用。
# 默认 macOS 使用 osascript,Linux 使用 notify-send。
command = "my-notifier"

[review]
agent = "codex"     # 默认审核 Agent;未设置时回退到 default_agent_kind,再回退到 claude
auto = false        # true:工作项报告完工后自动校验、审核和退回(自动审核)
max_rework = 2      # 自动审核最多连续退回同一个工作项几次
auto_done = false   # true:审核通过后自动接受,不需要你操作(自动接受)

[worktree]
# base_branch = "main"    # 新 worktree 从这里切出并合并回来;默认:主检出的当前分支
# setup = "pnpm install"  # 每次启动 Agent 前在 worktree 里运行
# setup_timeout_secs = 600 # 也限制复制 .worktreeinclude 所列文件的时间

[finalize]
# agent = "claude"        # 不设置:Done 立即生效;设置:先测试/合并/清理再 Done
# merge_args = ["--no-ff"] # 默认;用于合并到基础分支的 `git merge`
```

`item prompt` 会向已关联到工作项的 Agent 发送后续消息,并记录一条 `prompted` 事件。`--from-file -` 从标准输入读取。工作项没有关联 Agent,或它的 Agent 在另一个 Herdr 会话里时会失败;遇到 `agent_blocked` 或 `agent_prompt_stalled` 时**不会**自动重试,请先检查窗格再重发。TUI 的 `p` 键打开消息输入框,并在后台发送。没有送达时看板会说明原因,再按 `p` 可以取回写好的内容;直到这个工作项有消息送达,或者你退出看板。

`item focus`(TUI 中按 `f`)跳到正在处理工作项的地方:合并进行中时是收尾 Agent,审核进行中时是审核 Agent,否则是实现 Agent;有 Agent [启动时要你确认](#agent-启动时要你确认)时,先跳到它那里。该 Agent 不在运行时,依次跳到它所在的标签页和工作区;工作区也已关闭但 worktree 还在时,重新打开 worktree。没有地方可跳时会说明原因,例如工作项还没有启动,worktree 已在合并后删除,或 Agent 在另一个 Herdr 会话里。

`item prompt --capture`(可写作 `--capture 80`)还会在发送后读取 Agent 的最近输出(默认 40 行),记录为 `agent_output` 事件,上限 2 KB。`sync --capture` 会对每个状态发生变化的工作项做同样的事。捕获失败只会告警,不会让 prompt 或 sync 失败。两类事件都会出现在 TUI 详情浮层和 `item show --json` 中。

`report snapshot` 记录活跃冲刺今天的剩余点数与已完成点数。`sync`、TUI 刷新和 `sprint close` 也会尽力自动写入快照;同一天重复写入会更新当天的行。

`report burndown` 默认使用活跃冲刺(没有则用最近关闭的冲刺),支持 `--sprint NAME`,输出 Markdown 表格 + ASCII 条形图(其中 `|` 标记理想燃尽位置),或 `--format json` 输出 JSON。`--out` 写入文件。

TUI 中按 `B` 打开同一份燃尽图,Esc 或 `q` 关闭。图中有三条线,图例在图的右侧,窗口较窄时在图的上方,并写明最近一次快照当天的数值:

- `●` 和实线:剩余点数。
- `◇` 和虚线:范围,即剩余点数加已完成点数。
- 点线:理想线,从第一天的容量降到冲刺最后一天的 0。

每个 `●` 和 `◇` 是一次快照,画在它的真实日期上,所以没有标记的那天就没有快照。图下方的第一个和最后一个日期是冲刺的开始和结束,竖线标出今天。逾期的冲刺会继续画到结束日期的右边。

`report cfd` 从工作项的事件历史重建冲刺内每天各状态的数量,输出 Markdown 表格 + 堆叠条形图(`B` 待办、`R` 就绪、`I` 进行中、`X` 阻塞、`V` 评审、`D` 完成),或用 `--format json` 输出 JSON。它统计当前仍属于该冲刺、未归档的工作项。历史冲刺若其工作项已移出,重建结果会偏少。

TUI 中按 `F` 打开同样的累积流图。每天是一列,各状态从下往上堆叠:完成在最下面,待办在最上面,所以整列的高度就是当天的总数。图右侧的图例写明每个状态的颜色和图案,以及最近一天的数量。只要放得下,有工作项的状态至少占一行,因此工作项比行数多时,高度是近似值。

TUI 中按 `W` 打开泳道图:行为泳道、列为六种状态,格子内是该状态下的工作项 key。放不下的 key 只计数:`S-20 S-21 +3` 表示共五个工作项,格子太窄时只显示数量,例如 `+5`。Done 与看板一样,最近完成的排在最前。默认按工作项类型分组,按 `g` 可在类型、标签、Agent 之间循环;按标签分组时一个工作项会出现在它的每个标签泳道中。泳道图读取的是当前看板正在显示的工作项(受冲刺视图与过滤影响),归档项和已取消项不显示;`Esc` 或 `q` 关闭。

TUI 开着时,冲刺一关闭(包括由 CLI 或自动关闭),看板就会询问是否现在整理 Sprint Review;写完后再询问是否接着整理回顾。两步都可以跳过,之后随时按 `I` 和 `T` 打开。它们针对正在查看的冲刺(`V`),否则针对活跃冲刺或最近关闭的冲刺。

`retro write` 把回顾写入 `docs/retro/<冲刺名>.md`(或用 `--out`)。开头是看板记录的数据:日期、目标、容量、承诺点数、速率、关闭时剩余点数、已完成和退回 Backlog 的工作项、每次退回返工(Rework)与阻塞(Impediment)及其原因,以及各阶段耗时。"What went well / What to improve / Action items"小节留给你的笔记。已有文件不会被覆盖,除非传 `--force`;在终端中可用 `--edit` 打开 `$VISUAL` / `$EDITOR`。

加上 `--draft`,规划后端(`[sprint_planner]`)会根据看板记录起草这些笔记,并在你的编辑器中打开,确认后才写入文档。标记为 `[x]` 的行动项会进入 Product Backlog,其余只列在文档中。如果你选择不写入,或者文档无法写入,笔记会保留下来,下次 `retro write --draft` 从这份笔记继续,不再请规划器重新起草。没有终端或使用 `--json` 时只输出草稿。`--from FILE`(`-` 表示标准输入)写入这种格式的笔记。

TUI 中按 `T` 可以做同样的事:`d` 在后台起草,`e` 在编辑器中打开笔记,`Tab` 和 `Space` 选择行动项,`w` 写入。草稿必须先经过编辑器,`w` 才会写入。文档已存在时,由你选择覆盖还是保留。退出看板之前,尚未写入的笔记可以再按 `T` 恢复。

回顾行动项是可跟踪的工作,而不是文档里的勾选框。`retro add-action [--sprint NAME] "..."` 会在 Product Backlog 中创建一个 `improvement` 类型的工作项(默认优先级 2,`external_ref = retro:<sprint>`);`retro actions` 列出未完成的行动项(`--all` 包含已完成的)。`retro write` 会先列出往期回顾中仍未完成的行动项,并在 *Action items* 中列出本冲刺的行动项。冲刺规划器能看到未完成的改进项,并建议至少纳入一项到新冲刺。`improvement` 也可用于 `item new --kind`。

`sprint review [--sprint NAME]` 把冲刺的增量汇总到 `docs/review/<sprint>.md`(`--out PATH`,或 `--print` 输出到标准输出;已有文件除非 `--force` 否则保留)。只有满足完成定义的 Done 项才属于增量;DoD 未通过或被 `--force` 跳过门禁的 Done 项单独列在 *Not in the Increment* 中。每一项会显示合并的分支以及 finalize 门禁记录的 base 分支 commit。`--feedback "..."`(可重复)把每条反馈变成一个 Product Backlog 故事(`external_ref = review:<sprint>`,标签 `feedback`)。*Follow-ups* 一节列出这个冲刺的工作项上你还没有[处理](#遗留事项follow-up)的遗留事项。TUI 中按 `I` 打开同样的评审视图,`a` 添加反馈,`w` 写入文档(已有文档时先询问)。配置

```toml
[sprint_review]
tag = true             # 关闭冲刺时给 base 分支打 tag
# tag_prefix = "sprint/"
```

后,关闭冲刺会在 base 分支(`[worktree] base_branch`,否则为当前分支)上打 `sprint/<name>` tag,作为增量锚点。

`sprint start`、`sprint schedule` 与 `sprint edit` 支持 `--capacity N`(故事点);`sprint edit --clear-capacity` 可清除。容量会显示在 `sprint current` 中,但不会阻断任何操作。WIP 上限通过 `[wip_limits]` 配置;超过时 `item move` 与 TUI 状态栏会给出警告,但**不会阻止**移动。归档项不计入。

`report velocity` 列出最近关闭的冲刺:承诺点数(关闭时统计,不含 Cancelled)、完成点数(速率)、完成百分比与平均值。在该功能之前关闭的冲刺,承诺点数显示为 `-`。`report cycle` 列出 Done 工作项的前置时间(`created_at` → 完成)与周期时间(首次 In Progress → 完成),并给出平均值与中位数,可输出 Markdown 或 JSON。

`standup` 报告昨天(在时间窗口内到达 Review/Done 的工作项)、今天(In Progress)以及阻塞项。`--out` 会把 Markdown 报告写入文件。

在 TUI 中,`t` 会把同一份报告作为可滚动浮层打开,覆盖整个看板(而不只是当前视图中的冲刺)。`↑`/`↓`、`j`/`k` 和 PageUp/PageDown 滚动;`r` 根据最新看板状态重建快照,`w` 把 `standup-YYYY-MM-DD.md` 写到仓库根目录旁(若看板没有仓库,则写到当前工作目录)。Esc 或 `t` 关闭。

`sync` 和 `badges` 会在每个已关联标签页的窗格上发布 `scrum_key`、`scrum_status`、`scrum_agent`、`scrum_points` 和 `scrum_sprint` 令牌。在共享模式下,改为由工作区本身携带汇总:`scrum_items`、`scrum_working`、`scrum_blocked` 和 `scrum_review`。在 per-item 与 worktree 模式下,工作项令牌留在其专用工作区上。Herdr 会拒绝带点的令牌键,因此名称使用下划线。把这些自定义令牌加入你的侧边栏配置,例如 `rows = [["state_icon", "workspace", "tab"], ["agent", "$scrum_status"]]`。`startup` 钩子会在服务重启后为每个看板重新应用徽章。

`item edit` 不带参数时,会在一个简单模板上打开 `$VISUAL` / `$EDITOR` / `vi`。TUI 的 `e` 键做同样的事,并配合终端挂起/恢复。`/` 按键、标题、描述、验收标准、外部引用、Agent 或标签过滤;Enter 或 `Esc` 结束输入并保留过滤;之后按 `Esc` 或 `c` 清除过滤,选中的工作项保持选中。当前视图里没有匹配的工作项时,看板会说明这一点,并给出清除过滤的按键。

在编辑器里写好的内容,即使无法保存也不会丢失,无论是字段填错、标题为空、数据库拒绝保存,还是编辑器以错误状态退出。提示会写明哪个字段不对,以及内容保存在哪个文件(在状态目录的 `unsaved/` 中)。再次编辑同一个工作项(`item edit KEY` 或 `e`)会从这份内容继续,开头写明原因。在此之前,工作项的完整详情(`Enter`)会显示原因和这个文件的位置。要放弃这份内容,清空文件即可。保存成功后文件会被删除。在看板的表单中,编辑器出错时内容会留在表单里。`$VISUAL` 或 `$EDITOR` 为空等同于没有设置。

TUI 的 `n` 键打开完整的新建工作项表单:Title、Kind、Priority、Sprint、Points、Labels、Description、Acceptance 以及 Create 按钮。Tab / Shift-Tab 在字段之间移动。

Kind / Priority / Sprint 是下拉框:Enter 或 Space 打开列表,↑/↓ 选择,Enter 确认(←/→ 也可快速循环)。Description 和 Acceptance 会打开 `$EDITOR` 编辑多行文本,并在表单中显示预览。在 Create 上按 Enter 提交,Esc 取消。新工作项遵循 Sprint 字段:`auto` 加入活跃冲刺,`current` 要求存在活跃冲刺,`backlog` 则让工作项保持未分配。

<a id="esc-in-a-form"></a>
只有没改动过的表单,按一次 `Esc` 才会马上关闭。有改动时,第一次按 `Esc` 会保留表单并提示"再按一次放弃已输入的内容";再按一次才关闭,按其他键则继续编辑。所有带输入框的表单、冲刺评审里的反馈和冲刺规划器里正在输入的消息都是这样。打开时就带有内容的表单(例如冲刺天数、看板名称)只在内容改过时才提示。有内容可能丢失时,页脚显示 `Esc Esc 放弃`。

粘贴的文字会整段进入当前的输入框:不会提交表单,也不会触发快捷键;没有输入框时什么都不会发生。给 Agent 的消息、阻塞原因和备注、返工原因、描述、验收标准和规划器的输入保留换行;标题、标签、过滤等单行输入把换行换成空格;数字字段只接受其中的数字。

该模态框使用 ratatui 的 `Table` 对齐字段、每个下拉框使用 `List`、圆角 `Block` 边框以及居中的 `Create` 按钮。

TUI 的工作项操作与 CLI 对应:

| CLI | TUI |
|---|---|
| `item new` | `n` |
| `item edit` | `e` |
| `item move` | `m`(只列出合法流转) |
| `item move --to`(批量) | Space 标记后,`m` 一起移动 |
| `item archive`(批量) | `A` 归档所有已标记项 |
| `item unarchive` | `H` 显示 Archived 列,`A` 恢复已标记的归档项 |
| `item depend` / `item undepend` | `a`(工作项清单;输入文字过滤,`Space` 添加或移除) |
| — | `P`(加入活跃冲刺或移回 Backlog,也可处理所有标记项) |
| `item rank` | `[` / `]`(同一优先级组内;Done 列除外) |
| 撤销上一次移动 | `Ctrl-Z`(仅单项移动) |
| `item start` | `s`(Agent 类型下拉框 + 试运行开关;试运行显示提示词) |
| `item start`(多个 key) | Space 标记后,`s` 一起启动 |
| `item review start` | 在 Review 卡片上按 `v`(同一个 Agent/试运行表单);自动审核也会启动 |
| `item review cancel` | 审核进行中时按 `v`,再按 `c` |
| — | `D`(工作项的改动;见[查看改动](#查看改动)) |
| `item check` | —(自动审核会运行校验,按 `d` 接受时也会) |
| `item rework` | 在 Review 卡片上按 `w`(表单预填审核意见、未通过的校验或合并失败原因) |
| Review → Done | `d`(确认;配置 `[finalize]` 时先合并/清理) |
| `item finalize cancel` | 合并进行中时按 `d`,再按 `c` |
| `item prompt` | `p`(向已关联的 Agent 发送消息) |
| `item focus` | `f`(跳到正在处理工作项的 Agent,或它的标签页、工作区、worktree) |
| `item link` | `L` |
| `item unlink` | `U`(需确认) |
| `item block` / `item unblock` | `b` / `u`(原因/备注提示) |
| `item show` | Enter(只读浮层) |
| — | `i`(显示或隐藏各列下方的详情面板) |
| `item list` | 看板 + `/` 过滤 |
| `item list --status cancelled` | `C` 切换 Cancelled 列 |
| `item list --include-archived` | `H` 切换 Archived 列 |
| `standup` | `t`(可滚动浮层;`r` 刷新,`w` 写入 Markdown) |
| `sprint review` | `I`(`a` 添加反馈,`w` 写入文档) |
| `follow-up list` | `O`(`a` 切换显示全部或只看未处理) |
| `follow-up file` / `follow-up dismiss` | 按 `O`,再按 `n` / `x` |
| `retro write` | `T`(`d` 由规划后端起草,`e` 编辑笔记,`w` 写入文档) |
| `report burndown` | `B`(活跃冲刺或最近关闭冲刺的燃尽图) |
| `report cfd` | `F`(活跃冲刺或最近关闭冲刺的累积流图) |
| — | `W`(按类型/标签/Agent 分组的泳道图,`g` 切换维度) |

移动、启动、退回返工和接受的规则两边相同。被规则拒绝时,TUI 会说明在看板里能做什么。TUI 没有 `--force`,需要强制时请用 CLI。

启动、评审、返工、收尾和给 Agent 发消息都在后台 worker 中执行。确认后卡片会立即显示
`starting…`、`reviewing…`、`returning…`、`finalizing…` 或 `messaging…`,无需等待 Herdr
创建 tab、启动 Agent 或送达消息;同一工作项在运行期间再次触发这类操作会被拒绝。退出看板
不会等它们结束:正在发送的消息可能已经送达,却没有记入工作项历史。收尾 Agent 优先在事项自己的专用工作区
(per-item / worktree 模式)中新建 tab;若该工作区是共享的或已经关闭,则回落到
看板的共享工作区。`worktree` 工作项一进入 Done,它的工作区就会关闭,里面的收尾
Agent 也随之结束;它汇报的内容保留在工作项的事件历史里。

已取消的工作项默认隐藏,以保持看板的六列布局。按 `C` 追加一个变暗的 Cancelled 列;再按一次隐藏该列。`Cancelled → Backlog` 仍是合法移动(`m`),可用于重新打开工作项。有活跃冲刺时,“当前工作”视图的这一列只有该冲刺中取消的工作项;其余的用 `V` → **全部工作项** 查看。

归档项同理:按 `H` 追加一个变暗的 Archived 列(最近归档的排在最前)。归档卡片处于冻结状态,工作流操作会提示先恢复;对已标记的归档卡片按 `A` 即恢复。

`export` 将看板渲染为 Markdown、JSON、CSV 或 HTML;`--out` 写入文件。`--include-events` 会把事件历史加入 JSON 导出。

`import markdown` 把未勾选的 `- [ ]` / `* [ ]` 列表项导入为 Backlog 工作项。`import github` 使用 `gh issue list`(需安装 `gh` 并运行 `gh auth login`);open issue 会转成 task(标签含 `bug` 时转成 bug),保留标签,把 `github:owner/repo#N` 写入 `external_ref`,并按该引用跳过已导入的 issue。issue 正文被视为不可信外部文本:写入 description 时带警告头,并截断到 8000 字符。两个导入器都支持 `--dry-run`、`--json`、`--sprint auto|current|backlog`,并报告导入的 key、跳过的引用与被截断的正文。
`backup` 写入带版本号的 JSON 备份格式,包含所有冲刺及其工作项事件和遗留事项;`--out` 写入文件。`restore` 将备份插入以 `--as-slug` 指定的全新看板;该 slug 必须尚不存在。`--repo-root` 可覆盖备份中的仓库路径,`--dry-run` 只校验并打印数量而不写入。Herdr 的工作区/窗格/标签页/Agent 链接**不会**被恢复——恢复后需重新运行 `item start`。

详情面板(`i`)显示最近十条事件以及任何事件备注(阻塞原因、解除阻塞备注),时间为本地时间。当内容超过面板高度时,`J` / `K`(或 PageDown / PageUp)和 Home / End 可滚动;面板隐藏时这些键不起作用,再次显示时从头开始。在卡片上按 Enter 会以只读浮层打开同一份信息,并包含完整事件历史、时间戳以及自动换行的 Description / Acceptance 文本;`j`/`k`、PageUp/PageDown、Home/End 滚动,`r` 就地刷新快照(保留滚动位置),Esc / Enter 关闭。后台自动刷新不会改动浮层内容,避免阅读时文字跳动;但异步评审或收尾从 pending 进入最终状态时,浮层会自动就地刷新一次(保留滚动位置),让 `finalized` / `finalize failed` 结果和备注直接出现。面板和浮层都保留描述、完工报告以及审核者和收尾 Agent 备注里的换行与缩进,长行折行后保持对齐。站会、Sprint Review、回顾和规划器里的长行也是如此。

在 `m` 选择器中移动时仍保持阻塞语义:选择 Blocked 会打开与 `b` 相同的原因为提示框,并记录 `blocked_by=human`;把被阻塞的工作项移回 In Progress 会打开与 `u` 相同的备注提示框。

状态机是严格的:`Ready → In Progress → Review → Done`。

运行 `herdr-scrum --help` 查看完整命令列表。

## Agent 技能

`skills/herdr-scrum/` 是一个可移植的 [Agent Skill][agent-skills],教编码 Agent 通过 CLI 操作看板:读取活跃冲刺、创建并认领工作项、报告阻塞、把完成的工作移到 Review,以及生成站会报告。它遵循与看板相同的规则——最重要的是,**Done 默认是人的决定**,除非看板启用 `review.auto_done`;独立审核 Agent 只回写结论,从不自己把工作项移到 Done。

用 [`skills` CLI][skills-cli] 安装它。该 CLI 会索引包含 `skills/<name>/SKILL.md` 的公开仓库,检测已安装的 Agent,并把技能链接到它们的目录中:

```bash
npx skills add maybewaityou/herdr-scrum --skill herdr-scrum
```

`skills add` 默认安装到项目中;加 `-g` 用于用户级目录。它默认建立链接而非复制(`--copy` 可复制)。支持的 Agent 包括 Claude Code、Codex、pi、oh-my-pi(omp)和 Antigravity。

该技能附带一个小型 `scripts/scrum.sh` 包装脚本。它会依次通过 `HERDR_SCRUM_BIN`、`PATH`、检出目录的 `target/release/`、Herdr 插件安装位置,或可选的 `.herdr-scrum-bin` 文件来查找 `herdr-scrum` 二进制,因此 Agent 无需把二进制放在 `PATH` 上。

[agent-skills]: https://agentskills.io
[skills-cli]: https://skills.sh

## 发布

本仓库是一个普通的 GitHub 仓库。添加 `herdr-plugin` topic,让 Herdr 市场索引能收录它,然后用户就可以这样安装:

```bash
herdr plugin install maybewaityou/herdr-scrum --yes
```

给 `vX.Y.Z` 打 tag 会触发 `.github/workflows/release.yml`,先审计依赖,再发布 GitHub release,说明取自 CHANGELOG 中该版本的一节。发布不含预编译包,因为 Herdr 从源码构建插件。

## 安全

Herdr 插件是以你的用户身份运行的普通代码,可以调用完整的 Herdr CLI。安装第三方插件前请审查其清单和源码。

`cargo audit` 未发现漏洞或警告。日期与时间处理使用仍在积极维护的 [`jiff`](https://github.com/BurntSushi/jiff) 1.1,此前被 `RUSTSEC-2026-0543` 标记为无人维护的 `chrono` 依赖已被移除。

## 许可证

MIT,详见 [LICENSE](LICENSE)。

## 目录结构

- `herdr-plugin.toml` — Herdr 插件清单
- `scripts/` — 插件窗格入口(`open-standup.sh`、`show-standup.sh`、`show-diff.sh`)
- `skills/herdr-scrum/` — 用于从 Agent 驱动看板的可移植 Agent Skill
- `src/domain/` — 看板/工作项/冲刺类型以及状态机
- `src/store/` — SQLite schema、迁移与仓储层
- `src/service/` — 启动、编辑和元数据徽章工作流
- `src/herdr/` — Herdr CLI 的类型化客户端
- `src/tui/` — ratatui 看板
- `src/commands/` — CLI 子命令
