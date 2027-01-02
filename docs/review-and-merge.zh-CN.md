# 审核与合并

[← README](../README.zh-CN.md) · [English](review-and-merge.md) | **简体中文**

工作项从 Agent 报告完工到 Done 的过程。Agent 用[完工报告](#完工报告completion-report)交付;你[查看改动](#查看改动),也可以请[另一个 Agent 审核](#agent-审核);然后[接受](#接受与合并)它(可以同时合并),或退回[返工](#返工rework)。[自动审核](#自动审核automatic-review)和[自动接受](#自动接受automatic-acceptance)可以替你完成这些步骤。已合并的内容留在这台电脑上,直到你[推送](#推送已合并的工作)。

## 完工报告(Completion Report)

Agent 停下不等于完工:它可能只是在提问。因此任务简报要求它明确报告,最后一步是运行:

```bash
herdr-scrum --board my-repo item move S-12 review --summary "加了重试;测试通过"
```

这条命令把工作项移到 Review 并保存总结(较长时用 `--summary-file FILE`,`-` 表示标准输入)。`item show`、TUI 详情和审核简报都会显示这份报告。审核简报在报告的每一行前面加上 `>`,并标明它在哪里结束,所以报告里的文字不会被当成简报的内容。Agent 受阻时,先运行 `item block S-12 --reason "..."` 再提问,得到答复后运行 `item unblock S-12`。简报里的命令写明了看板,并指向生成简报的那个版本。

没有报告就停下的工作项仍会进入 Review,以免无人注意,但会被标明:卡片上显示 `⚠ no report`(中文界面为 `⚠ 未报告完工`),详情、Done 确认框、`item show`、审核简报和通知里也有说明。如果 Agent 只是有问题,答复它即可;它在 Review 中也能补交报告,标记随之消失。工作项回到 In Progress 后,旧报告只保留在历史里。

其他机器上的 Agent 用同样的方式报告,工作项随后在主机上审核和合并,见[其他机器做完的工作项](machines.zh-CN.md#其他机器做完的工作项)。

## 查看改动

在 TUI 中按 `D` 查看工作项改了什么,接受之前先看一眼。工作项在 Review 时,改动有多大(例如 `+131 -36`)[写在卡片上](board.zh-CN.md#卡片)。看板不自带 diff 查看器,而是在盖住看板的 Herdr 窗格里运行你配置的命令,工作目录是工作项的 worktree。命令结束后回到看板。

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
- 工作项由[另一台机器](machines.zh-CN.md#查看那里的工作)上的 Agent 处理时,提交随它的完工报告送回。在那之前,`D` 会说明它们在哪台机器上。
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

写好评论后按 `E` 发送。按 `q` 退出后,`item rework` 会把工作项连同全部评论退回给它的 Agent;没有评论就什么也不做。`plannotator-tui` 会在末尾附加一段说明,要求 Agent 先不要改代码,所以这里用 `sed` 去掉它。窗格要能在 Herdr 服务端的 `PATH` 中找到这两个程序;`herdr-scrum` 的链接方法见[安装](../README.zh-CN.md#安装)。

## 完成定义(Definition of Done)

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
# max_running = 1    # 这台电脑最多同时校验几个工作项,见「校验队列」

# 看板级覆盖(替换全局 DoD):
[boards.my-repo.dod]
items = [{ text = "文档可构建", check = "mdbook build" }]
enforce = "block"
```

- 内置任务简报(en/zh)通过 `{definition_of_done}` 占位符包含清单;自定义 `[start]` 模板省略该占位符时会自动追加。`worktree` 模式下清单不写校验命令,只标明哪些条目由 [`item check`](#item-check) 校验,因为 Agent 运行的是它;`shared` 和 `per-item` 模式下 Agent 自己运行校验命令,清单会写出来。
- 审核简报要求审核 Agent 用 `item review finish ... --dod-json '[{"text":"单元测试通过","met":true}]'` 逐条给出结论(按 `text` 或从 1 开始的 `index` 匹配)。`enforce` 不为 `off` 时,通过结论必须覆盖所有条目且不能通过未满足的条目(`block` 拒绝记录,`warn` 记录并警告)。校验[已经通过](#passed-checks)的条目可以不写。
- 接受 Review → Done(CLI `item move`、批量移动、TUI `d` 对话框、`review.auto_done`)时,会在工作项的检出中运行带 `check` 的条目(worktree 模式下在该 worktree 内,否则在看板仓库)。校验失败或审核者标记未满足的条目视为失败:`warn` 打印后仍移动,`block` 拒绝移动。在 CLI 中可用 `--force` 跳过门禁并记录 `dod_bypassed` 事件;每次校验连同它对应的提交记录为 `dod_checked` 事件。
- <a id="gone-worktree"></a>`worktree` 模式下,主检出里没有工作项的代码时,不会在那里校验:工作项的分支还在、却没有 worktree 时,`item check` 和接受都会被拒绝,并给出把 worktree 开回来的命令。这条命令会在看板记录的位置重新开出 worktree,即使 Herdr 后来被设置为在别的目录创建 worktree。如果只是目录被删、Git 仍登记着 worktree,会先在原来的位置重新开出它,并警告其中没有提交的改动已经没有了;只清除这一个登记,被[锁住](working-with-agents.zh-CN.md#worktree)的不会清除,拒绝会说明原因。目录还在、里面却检出了别的分支或处于 detached HEAD 时,什么都不改动:拒绝会给出在那个目录里切回工作项分支的 `git -C ... switch ...` 命令。`enforce = "warn"` 时照样接受,只给出警告。在分支当前的提交上已经通过的校验仍然有效;分支的提交都已经在基础分支里时(例如合并之后被中断),接受会跳过校验并给出警告,不要求把 worktree 开回来。重新开出 worktree 不会[准备 worktree](working-with-agents.zh-CN.md#准备-worktree),校验需要时请在里面自己运行 `setup`。主检出就在工作项的分支上,或者工作项没有分支时,校验在主检出里运行。把 `workspace_mode` 从 `worktree` 改成 `shared` 或 `per-item` 以后,只要工作项的分支上还有基础分支没有的提交,校验也仍按分支进行,worktree 已经移除时会在看板记录的位置重新开出它;分支上没有提交或提交都已合并时,按新的模式走。分支检出在你自己的目录里时,只有看板没有启动过的工作项才在那里校验,否则会[被拒绝](working-with-agents.zh-CN.md#checkout-of-your-own)。
- 你的 shell 能找到的程序,校验也能找到,从 Herdr 里的看板运行时也一样,见[用哪个 `PATH`](working-with-agents.zh-CN.md#setup-和校验用哪个-path)。
- 在检出当前的提交上已经通过的校验不会重复运行。前提是检出没有未提交的改动(包括未跟踪的文件);命令改了就算另一条校验。
- <a id="passed-checks"></a>`worktree` 模式下,工作项的提交通过了全部校验之后,审核者和收尾 Agent 也不再重复运行。审核简报会列出这些结果,并请审核者把时间用在读代码、运行与验收标准有关的测试和实际试用上。审核者没有写到的条目按校验结果补上,在 `--json` 中带有 `checked_commit`;它写了不满足时以它为准。合并带来新提交时,收尾 Agent 仍然要测试。
- `item show`(`--json` 中的 `"dod"`)、TUI 详情面板与 Done 确认框以 `[x]` 满足、`[!]` 失败、`[ ]` 未验证显示每一条。`item show` 和详情还会显示失败校验的命令与输出结尾。
- `doctor` 会报告空条目、重复条目,以及 `block` 却没有任何校验命令。

启用 DoD 校验时 TUI 会拒绝批量 Done,确保校验总是在后台逐个运行。

### 校验队列(Check Queue)

几个工作项的校验可以同时运行。电脑忙不过来时,可以设置最多同时运行几份:

```toml
[dod]
max_running = 1
```

已经有这么多份在运行时,后来的先排队,先来后到:

- 整台电脑只有一个队列,所有看板的校验都在里面:Agent 或你运行的 `item check`、自动审核运行的,以及接受工作项时还要补做的。每台电脑用自己的设置,[别的机器](machines.zh-CN.md#在另一台机器上启动工作项)交给它的工作项也一样。`doctor` 会显示上限。
- 排队时卡片显示「排队校验 · 前面 2 项」,详情也写在排队校验、前面几项,`item show` 写 `queued to be checked · 2 ahead`。正在运行的也算在前面。接受工作项时还要补做校验而在队列里等,也是这样:`item show` 在 `dod checks` 下面同样写明,`item show --json` 把前面的份数写在 `acceptance_ahead`(不在等时为 `null`),`check_round.ahead` 只管校验轮次。工作项留在原来的列,等校验的 Agent [不算停下](working-with-agents.zh-CN.md#工作项怎样跟随-agent)。别的机器上的副本也显示同样的数字,由主机写进副本,可能稍晚。
- `max_running` 大于 1 时,等同一个检出目录的校验不占名额,等待期间别的目录里的校验可以先进来。共用一个检出的工作项(`shared` 和 `per-item` 模式)仍然依次使用它,其他情况下还是先来后到。`worktree` 模式里每个工作项有自己的检出,所以没有变化。
- 排队的时间不算进 `timeout_secs`。
- 按 Ctrl-C,或者排队、校验的进程被杀时,后面的马上接上。重新开始的排到最后,所以给 Agent 工具设的超时要把排队的时间也算进去。
- 在当前提交上已经全部通过的,不用排队。
- 收尾 Agent 自己运行的测试不排队,其他不通过 `herdr-scrum` 运行的也不排队,例如 `shared` 和 `per-item` 模式里 Agent 自己运行的校验命令。
- 改了上限以后,只对之后开始的校验有效。

### 其他机器上的校验

工作项[在其他机器上进行](machines.zh-CN.md#其他机器做完的工作项)时,它的校验在那台机器上、在 Agent 的 worktree 里运行。报告到达之前,主机上的 `item check` 会被拒绝,并说明工作项在哪台机器上。

- 结果随报告一起送来,对报告的那个提交有效。已经通过的,主机不再重复,详情和 `item show` 会写明在哪里运行过:`在 mini 上校验 ✓`。
- 在那里没有通过或者没有运行的,和其他工作项一样在主机上运行。
- 合并带来新提交时,收尾 Agent 照常重新测试。

## Agent 审核

`item review start` 会为 Review 工作项启动一个独立的审核 Agent:它运行在单独的窗格(绝不会是实现 Agent),收到包含验收标准、检出路径与一次性 token 的只读任务简报,最后通过 `item review finish` 回写 `approved` 或 `rejected`。审核通过会在卡片上标记「Agent 已通过」,但默认仍停在 Review 等人工确认;只有启用 [`[review] auto_done`](#自动接受automatic-acceptance) 才会自动接受。驳回会把备注留在工作项上,同样停在 Review 由人决定下一步,可用 [`item rework`](#返工rework) 退回;[自动审核](#自动审核automatic-review)会自己请审核者,并自动退回被驳回的工作项。

TUI 在 Review 卡片上按 `v` 打开审核表单。`[review] agent` 决定其中默认选中的 Agent(其次回退到 `default_agent_kind`,最后是 `claude`),仍可在下拉框中临时修改。

```toml
[review]
agent = "codex"     # 默认审核 Agent;未设置时回退到 default_agent_kind,再回退到 claude
# fallback_agent = "pi"  # Codex 额度不够时由谁审核;默认没有
auto = false        # true:工作项报告完工后自动校验、审核和退回(自动审核)
max_rework = 2      # 自动审核最多连续退回同一个工作项几次
auto_done = false   # true:审核通过后自动接受,不需要你操作(自动接受)
```

### <a id="fallback"></a>Codex 额度不够时

设置了 `fallback_agent` 时,每次启动审核者都会现查 Codex 的额度。5 小时或每周的额度用到 90%,或者 Codex 已经不能用,这一次就由兜底的 Agent 审核。额度恢复以后,下一次审核自动用回 Codex,不用改设置。看板可以在 `[boards.<slug>.review]` 里单独写 `fallback_agent`,写 `""` 表示这个看板不用。

- [自动审核](#自动审核automatic-review)途中额度用完时,这一轮取消,马上由兜底的 Agent 重新审核同一个提交。不通知你,也不算一次返工。这样最多换一次:兜底的 Agent 也没有给出结论时,就需要你处理。看板查看时额度已经恢复的(例如电脑睡了几个小时),改为由配置的审核者把同一个提交再审一次;它还没有给出结论时,同样需要你处理。
- 正在进行的审核不会因为额度恢复而换回 Codex。
- 你用 `--agent` 或在表单里选了 Agent 时,不管额度还剩多少,都用你选的。写了 `--agent-arg` 也算选了,因为参数只适用于一种 Agent。
- 查询不消耗额度,大约 3 秒,最多 20 秒,在启动审核者的标签页里进行,看板和其他审核不用等。查不到时(Codex 没有安装、没有登录、版本太旧或回答太慢),由审核记录里最近一次写下的短缺决定;额度属于账号,所以所有看板都算。它写明的恢复时间还没到,就仍然当作额度用完,由兜底的 Agent 审核;时间已经过了,或者从来没有记录,就和原来一样由 Codex 审核。自动审核中审核者没有给出结论就停下、看板再查额度也查不到时,同样按这条判断:记录写明还没恢复,就由兜底的 Agent 审核同一个提交,仍然只换一次;否则需要你处理。
- `item show`、`item review show`、详情和历史写明这一轮用的是哪种 Agent;用了兜底的时,还写明原因和额度什么时候恢复。`herdr-scrum doctor` 会说明现在会由谁审核。
- 只记录不够用的那一项额度的数字,不记录任何账号信息。

目前只有 Codex 能查额度。`agent` 是其他 Agent 时 `fallback_agent` 不起作用,`doctor` 会指出来。

### 审核者什么时候驳回

审核简报写明了什么情况才值得退回。有下面的问题时,审核者会驳回:

- 验收标准或完成定义在实际会遇到的情况下没有满足;
- 有会造成错误结果、崩溃、丢失数据或安全问题的缺陷;
- 改坏了原有的行为;
- 缺少证据,无法确认以上几点;
- `worktree` 模式下,实现依赖没有提交的改动。

其他的(罕见的组合、措辞、风格等)不影响通过。其中值得以后处理的,审核者记为[遗留事项](#遗留事项follow-up),由你决定要不要另开工作项;`item show` 和 TUI 详情会显示它们以及完整的备注。[完工报告](#完工报告completion-report)里写明的限制也用同一个门槛判断。[返工](#返工rework)之后的审核简报会列出上次接受以来历次退回的原因,包括你写的和自动审核给出的。审核者先核对这些原因是否已经解决;你提出的原因没有解决时,同样会驳回。

`worktree` 模式下配置了 `[finalize] agent` 时,简报还会写明:和基础分支有冲突、落后于基础分支都不是驳回的理由,由收尾 Agent 在[接受之后](#接受与合并)处理。没有配置收尾 Agent,或者在 `shared`、`per-item` 模式下,没有人会处理冲突,所以简报里没有这一条。

### 验收标准

审核者逐条判断验收标准。其中每个 Markdown 列表项(`- ...`、`1. ...`,嵌套的也算)是一条;没有列表时整段算一条。审核简报给它们编号,`--criteria-json` 按编号(`index`)或原文(`text`)给出每一条的结论。只要有一条不满足或没有结论,就不能给出 `approved`,命令会报错且什么都不记录;这与 `[dod] enforce` 无关。`item show`(`--json` 中的 `criteria`)、TUI 详情与 Done 确认框以 `[x]` 满足、`[!]` 不满足、`[ ]` 未判断显示每一条,并附上审核者的备注。[返工](#返工rework)的原因里会预先列出不满足的条目。审核之后改过的条目算作未判断。无论结论如何,是否接受仍由你决定。

<a id="changed-criteria"></a>工作进行中,谁都可以[编辑工作项](commands.zh-CN.md#编辑工作项),包括按这些标准接受审核的那个 Agent。如果工作开始之后验收标准或描述变了,审核简报还会列出改之前的内容,并写明什么时候改的、是人改的还是 Agent 改的。你做的改动直接算数。Agent 做的改动要有审核者能核实的理由;没有理由就放宽了要求时,审核者按改之前的内容审核。工作从启动、移到 In Progress 或派发到其他机器时开始。从 Blocked 回来或退回返工的工作项仍是同一次工作,所以改动会一直留在简报里。Agent 做的改动会一直列出到工作项被接受,即使它退回 Ready 又重新开始也一样;人做的改动在工作继续时留在简报里,退回 Ready 重新开始后就不再列出。工作项被接受之后重新打开时,接受之前的改动不再列出。内容又改回开始时的样子,就不再列出。

### 审核轮次

token 不会出现在 `--json` 或 `item review show` 中;工作项离开 Review 或审核 Agent 未给结论就退出时,待处理审核会自动取消。每轮审核只属于当次 Review 停留:离开 Review 后旧结论即被取代,因此返工后经 Ready/In Progress 再次进入 Review 时,不会在新审核开始前重新显示上一次的驳回结果;旧轮次仍保留在 `item review show` 的历史里。

### 取消审核或合并

审核进行中时按 `v`,会显示审核者是谁、已经进行了多久;合并进行中时按 `d`,同样显示收尾 Agent 的情况。在弹窗里按 `f` 跳到那个 Agent,按 `c` 再按 `y` 确认后取消这次审核或合并,结果和 `item review cancel`、`item finalize cancel` 相同。工作项留在 Review,可以马上重新审核、接受或退回;自动审核不再处理它,由你决定下一步。弹窗打开期间已经结束的审核或合并不会被取消。[排队等待合并](#一次只合并一项)的工作项也这样取消排队。

## 返工(Rework)

`item rework KEY "原因"` 一步把工作项从 Review 退回:移动到 In Progress、把原因告诉实现 Agent,并把完整原因作为 `rework_requested` 事件写入历史。`--from-file FILE` 从文件读取原因,`-` 表示标准输入。

- 工作项的 Agent 还在运行,而且能确认是同一个(见[给 Agent 发消息](working-with-agents.zh-CN.md#给-agent-发消息))时,直接把原因发给它。
- Agent 已退出,或者另一个 Agent 用了它的名字或窗格、无法确认是同一个时,在原来工作的地方启动新 Agent;`worktree` 模式下就是同一个 worktree。它的任务简报附上历次退回原因。`--agent` 与 `--agent-arg` 的用法与 `item start` 相同。如果是另一个 Agent 用了它的名字或窗格,命令和看板会说明为什么改由新启动的 Agent 接收退回原因。
- Agent 停在审批或提问上(Waiting for Approval)时什么都不做:请先处理它,再重新退回。另起一个 Agent 会同时改动相同的文件。

在[另一台机器](machines.zh-CN.md#退回返工)上做的工作项会回到那台机器,由那台电脑做同样的事。

[自动审核](#自动审核automatic-review)也这样退回工作项,历史中记为 `auto_rework_requested` 事件。因为[合并失败](#unmerged)而退回时,事件和发给 Agent 的消息都会写明。

每次返工都在事件的 `payload_json` 里记下它是怎么退回的:审核者驳回是 `review`(同时记下审核 Agent 的种类),校验没有通过是 `checks`,合并失败是 `merge`,你退回的是 `human`。[卡片和详情](board.zh-CN.md#卡片)以及 `item show` 都会显示,另一台机器上的看板也从副本里显示同样的记录。`item show --json` 里的 `rework` 是上次被接受以后最近的一次退回,没有时是 `null`:包含 `at`、`by`(审核 Agent 的种类、`checks`、`finalizer`、`human`,审核 Agent 的种类未知时是 `reviewer`)、`kind`(`review`、`checks`、`merge`、`human`)、`reason`,以及 `count`(这以后一共退回了几次)。旧版本留下的记录没有种类,只显示成被退回,不会从原因的文字去猜。用 `item move` 移回 In Progress 不算返工。

还有待处理的审核([自动审核](#自动审核automatic-review)因为没有结论而停下时除外)或 finalize([收尾 Agent 没有结果就停下](#收尾-agent-没有结果就停下)时除外)、原因无法送达,或新 Agent 没能启动时,工作项也会留在 Review。未完成的依赖会像阻止启动一样阻止返工,在 CLI 中可用 `--force` 跳过该检查。

在 TUI 中,对 Review 工作项按 `w` 会打开预填了原因的表单:审核者的意见和未满足的完成定义条目、没有通过的校验,或者合并失败的原因,以最晚的为准。直接输入可在末尾补充,点一下在[多行输入框](board.zh-CN.md#多行输入框)里修改,按 Enter 在 `$EDITOR` 中编辑,再按 Tab 和 Enter 发送。发送失败时,下次按 `w` 会恢复你写的内容。用 `m` 移动到 In Progress 仍然只改状态。

## 接受与合并

**Done 必须从 Review 接受**,除非启用 [`[review] auto_done`](#自动接受automatic-acceptance),否则都由你来接受;TUI 的 `d` 键会打开确认对话框,放不下时用 `j` / `k` 滚动。工作项现在还不能接受时,原因留在对话框顶部,用错误的颜色显示,窗口只有几行时也能看见。

配置 `[finalize] agent` 后,接受 Review 工作项时不会立即移动,而是启动一个收尾 Agent;另一项正在合并时,工作项先进入[合并队列](#一次只合并一项)。收尾 Agent 在工作项的 worktree 里把启动时记录的基础分支合入工作项分支(由旧版本启动的工作项没有记录,使用现在启动会得到的分支)并运行测试,然后调用 `item finalize finish`。如果没有合入新提交,而且工作项的提交[已经通过](#passed-checks)完成定义的全部校验,就不再测试,因为要合并的正是这个提交。该命令用 `merge_args`(默认 `--no-ff`)把测试过的内容合并到基础分支,移除 Git worktree,清除工作项关联并 `Review → Done`,删除工作项的本地分支,最后关闭实现 agent 的 workspace/tab/pane。

基础分支只在这个命令里推进,而且是在测试之后:

- 测试失败,或 worktree 里还有未提交的改动或未跟踪的文件时,基础分支不变。工作项留在 Review,`finalize failed` 事件会记录原因,工作区保持打开。自动接受的工作项必须改代码时,会[退回给它的 Agent](#unmerged)。
- Agent 合入基础分支之后,基础分支又有了新提交(例如你自己提交的)时,`finish` 不做任何改动,并要求 Agent 重新合并和测试。
- <a id="only-what-was-accepted"></a>只合并接受过的内容:你接受时(校验开始之前)工作项分支所在的提交;没有人接受、由审核者批准的,就是它批准的那个提交。之后分支又有了别的提交时,`finish` 什么都不合并,工作项留在 Review,原因里写明多了哪些提交。看过之后重新接受即可;自动审核开着时,Agent 报告之后[会审核它们](#reported-during-a-merge)。合并提交不算,因为收尾 Agent 合入基础分支、解决冲突时产生的就是这种提交;但合并从别处带进来的提交要算。在 herdr-scrum 开始记录这个提交之前接受的工作项,需要再接受一次。
- <a id="extra-changes"></a>这样的合并提交如果还改了没有冲突的文件,照样合并,但你能看到是哪些文件。`finish` 会在内存里把接受之后的每个合并提交重做一遍,再比较两者。多出来的改动往往是正常的:迁移换了编号,或者另一边改了名字,这里的代码跟着改。所以它不需要你处理,也不发通知。工作项的历史写明是哪个提交、哪些文件(最多 8 个,其余写数量),以及查看它们的命令,例如 `git -C ~/demo show --remerge-diff 1a2b3c4d5e6f`。这条命令也显示冲突是怎么解决的;冲突过的文件不列出来。看板的详情在「额外改动」里列出这些文件;`item finalize finish`、`item finalize show` 和 `item show` 也会显示,`--json` 里是 `extra_changes`。这需要 [Git 2.38 或更新的版本](machines.zh-CN.md#支持的系统);版本更旧、Git 出错或超过 5 秒时,照常合并。
- 停在基础分支上的检出(通常是主检出)会快进。如果会覆盖未提交或被忽略的文件,就什么都不推进:文件保持原样,收尾记为失败。停在其他分支上的检出不受影响。
- `finish` 推进基础分支之后被中断(例如电脑关机)时,合并保留。让收尾 Agent 再运行一次 `finish`,或者重新接受工作项:不会合并两次,剩下的步骤会做完,worktree 已经移除或者你已经解除工作项的关联时也一样。这时工作项的分支如果检出在别的目录里,那个检出和其中的文件都保留,分支也保留。
- `finish` 在那之前被中断时,什么都没有合并,工作项的 worktree 可能停在 detached HEAD。工作项不会因此变成 Done:只要它的分支有基础分支没有的提交,又没有检出在工作项的 worktree 里,接受就会被拒绝,工作项留在 Review。你移除了 worktree 或删掉了它的目录时也一样。拒绝会给出恢复 worktree 的命令,运行之后重新接受即可。没有分支、或分支没有新提交的工作项照常接受。内容已经用别的方式合并(例如压成一个提交)时,用 `--force` 接受。
- <a id="own-worktree"></a>只有看板为工作项建的 worktree 才会用来合并,也只有它会被移除。你把工作项的分支检出到了自己的目录或主检出里,而分支还没有合并时,接受会被拒绝,那个目录里什么都不会发生。拒绝给出的命令把分支换回工作项的 worktree:你的目录保留全部文件,停在同一个提交上(detached HEAD);主检出则切回基础分支。

  看板建 worktree 时会记录它的路径,并按这个路径认出它。由旧版本启动的工作项,以及从备份恢复的工作项,没有这条记录。这时只有恰好位于 Herdr 会建它的那个目录里的才算:Herdr 设置中 `[worktrees]` 的 `directory` 下的 `<仓库>/<分支>`。你后来改过这个设置时,接受会被拒绝,拒绝给出的命令会在新的位置为这个分支开出新的 worktree。

  没有看板启动过这个工作项的记录时,例如你在自己建的 worktree 里做了它,里面的工作就是你的:什么都不会合并或移除,拒绝会给出由你自己合并这个分支的命令。合并之后重新接受即可。
- 看板的仓库目录不在时(例如所在的磁盘没有挂载),无法确认哪些内容已经合并。在分支上启动过的工作项这时留在 Review,拒绝会写明是哪个目录;目录回来后重新接受即可。

收尾 Agent 在你接受之后,或 `auto_done` 接受审核通过的工作项之后才运行。要不要接受从不由它决定,它只负责随后的测试、合并和清理。

```toml
[finalize]
# agent = "claude"        # 不设置:Done 立即生效;设置:先测试/合并/清理再 Done
# merge_args = ["--no-ff"] # 默认;用于合并到基础分支的 `git merge`
# prepare_ahead = true     # 默认 false;见「提前准备下一项」
```

`merge_args` 不影响冲突的解决方式,因为冲突由 Agent 事先在工作项分支上解决。`--squash` 和 `--no-commit` 不可用:工作项分支必须真正合并。

`item move ... done --force` 可跳过门禁;门禁启用时批量 Done 会被拒绝。TUI 的 `d` 确认走同一后台流程,卡片显示「排队合并」/ `finalizing` / `finalize failed` /「⚠ 需要你处理」。

有 worktree 的工作项,审核 Agent、校验和收尾 Agent 都在[它自己的工作区](working-with-agents.zh-CN.md#每个工作项一个工作区)里新建标签页;你关掉了它,就重新打开。`per-item` 模式下,校验和收尾 Agent 在实现 Agent 的工作区里;它已经关闭时,使用看板的共享工作区。合并在移除 worktree 之后被中断时,接着做完的收尾 Agent 在仓库的工作区里,即使你在别处检出了工作项的分支。`worktree` 工作项一进入 Done,它的工作区就会关闭,里面的收尾 Agent 也随之结束;它汇报的内容保留在工作项的事件历史里。这些 Agent 留在后台的程序[也会一起结束](working-with-agents.zh-CN.md#agent-留在后台的程序)。

### 一次只合并一项

同一个看板一次只合并一项。这期间接受的其他工作项进入合并队列,按接受的先后排队,轮到时自动开始;是你接受的还是由 [`auto_done`](#自动接受automatic-acceptance) 接受的,没有区别。这样每一项都在前面各项的基础上合并和测试,不会因为别的工作项先合并完而重来。

- 详情、`item show` 和 `item finalize show` 显示「排队等待合并 · 前面 2 项」或「排队等待合并 · 下一项」(命令行里是 `queued to be merged · 2 ahead` 和 `· next`)。卡片上地方小,显示「排队合并 · 前面 2 项」。`--json` 里这一轮的 `state` 是 `queued`,`ahead` 是前面还有几项。工作项留在 Review,但不算[轮到你](board.zh-CN.md#轮到你),也不发通知。
- 前一项合并完成、失败或被取消后,轮到下一项。正在合并的一项停下来等你时也让出位置:收尾 Agent [没有结果就停下](#收尾-agent-没有结果就停下)、[停在审批上](working-with-agents.zh-CN.md#agent-在-review-里等你),或者已经不在。它之后仍然可以继续,`finish` 会照常检查基础分支有没有新提交。收尾 Agent 只是在[等自己的测试](#finalizer-tests)时,保留位置。
- 要取消排队,在工作项上按 `d`,再按 `c` 和 `y`,或者运行 `item finalize cancel`。它留在 Review,正在进行的合并不受影响。由 `auto_done` 接受的工作项也可以用 `item review cancel` 取消排队;你自己接受的,这个命令不会撤销,只会报错并提示改用 `item finalize cancel`。工作项被退回、移走、归档、重新请人审核,或者它的 Agent 再次报告完工时,也会离开队列。
- 你接受的工作项,轮到时就合并,除非它又有了[新提交](#only-what-was-accepted):那时不会启动收尾 Agent,工作项留在 Review。`auto_done` 接受的会先[再检查一次](#自动接受automatic-acceptance)。
- 收尾 Agent 启动失败时,工作项留在 Review,历史里写明原因,并[通知你一次](facilitator-and-notifications.zh-CN.md#通知),后面的一项接着开始。
- 不需要打开看板;关掉 Herdr 或重启电脑也不会改变队列。结束一次合并的命令会接着启动下一项,在工作项旁边的 Herdr 标签页里进行,做完自动关闭。收尾 Agent 的沙箱让这个命令访问不到 Herdr 时,由下一次同步来做。
- 不同的看板互不等待。没有分支要合并的工作项(`shared` 和 `per-item` 模式)不用排队。有几个 Herdr 会话时,见[工作项在哪个会话里合并](working-with-agents.zh-CN.md#多个-herdr-会话)。

### 提前准备下一项

工作项扎堆时,一次合并的时间几乎都花在编译和测试上。打开这个设置后,下一项把原本只能等待的时间用起来:

```toml
[finalize]
prepare_ahead = true  # 默认 false;每个看板可以有自己的值
```

一项合并开始测试后,第二个收尾 Agent 就把下一项和前一项的提交合在一起,测试合并后的结果。前一项合并成功,而且基础分支没有别的新提交时,下一项紧接着合并,不再编译和测试。最后的合并仍然一次一项,顺序不变;同时只提前准备一项。

- 卡片、详情和 `item show` 写明进度:先是「提前准备」,准备好以后是「已提前准备好 · 等 S-1 合并」(命令行里是 `preparing ahead` 和 `prepared ahead · waits until S-1 is merged`)。`--json` 里这一轮的 `state` 仍然是 `queued`,`prepared_ahead` 里有进度 `state`(`starting`、`preparing`、`ready` 或 `failed`)、排在它前面的工作项 `after` 和 `agent`。
- 前一项失败、被取消或退回,它的收尾 Agent 没有结果就停下或停在等你回答上,或者基础分支有了别的提交时,准备的结果作废,下一项照常合并,和没有这个设置时一样。历史里写明原因(`prepared_ahead_void`):前一项没有合并时,写出是哪一项,如 `S-1 was not merged`;只有基础分支真的多了前一项没有带来的提交时,才写它有新提交(`main has new commits`)。
- 前一项的提交不会进入下一项的分支:准备在单独的检出目录里进行,它在工作项的 worktree 旁边,名字里有 `-ahead-`。工作项的分支和 worktree 一直是你接受时的样子。这个检出目录不再需要时会被删除:文件在后台删,删完之前名字以 `.removed` 结尾,启动删除的标签页关闭了也会删完。没删完的(例如中途重启了电脑),下一次同步接着删。删不掉的(例如是别的用户写的),每小时再试一次。
- 准备时出现的冲突或测试失败,只在前一项合并成功以后才算数,因为问题可能出在前一项。在那以前不会通知你;收尾 Agent 停下或者有问题要问时也一样,轮到这一项时才需要你处理。
- `auto_done` 接受的工作项,轮到时照样[再检查一次](#自动接受automatic-acceptance)。你退回、移走或取消排队的工作项,会停止准备。
- 代价是同时有两份编译和测试,新的检出目录要从头编译,而且收尾 Agent 用掉的 token 可能白费。这个检出目录和 worktree 一样[准备](working-with-agents.zh-CN.md#准备-worktree)。

### 工作项的分支

只有当工作项分支仍然是测试并合并过的那个提交时,才会删除它,与主检出停在哪个分支无关。如果它在别的 worktree 里检出,就保留分支,`finish` 给出警告,工作项照样进入 Done。如果它又有了[新提交](#only-what-was-accepted),工作项不会进入 Done。没有经过合并就进入 Done 的工作项(用了 `--force`,或看板没有配置收尾 Agent)保留分支。没有配置收尾 Agent 时,依赖它的[排队的工作项](working-with-agents.zh-CN.md#排队启动)会等到你合并了这个分支。重新打开分支已删除的工作项时,下一次启动会从当前的基础分支切出新分支。

### 收尾 Agent 没有结果就停下

收尾 Agent 也可能没有记录结果就停下,因为它有问题要问,或者忘了记录。这时卡片显示「⚠ 需要你处理」,不再显示 `finalizing`;详情和 `item show` 说明是哪个收尾 Agent;`notifications.enabled` 开启时[通知你一次](facilitator-and-notifications.zh-CN.md#通知)。工作项是你接受的还是由 [`auto_done`](#自动接受automatic-acceptance) 接受的,没有区别。你可以:

- 到它的标签页里答复(按 `f` 跳过去)。它继续工作后,卡片又显示 `finalizing`,之后给出的结果照样有效。如果它再次停下,会再通知你一次。
- 不等它,直接重新接受、退回或重新请人审核,不必先运行 `item finalize cancel`。原来那次合并随即取消,迟到的结果不再起作用。

刚拿到任务简报的收尾 Agent 有 20 秒的时间开始工作。

<a id="finalizer-tests"></a>收尾 Agent 在后台启动测试,结束这一轮、等测试跑完,不算停下。卡片仍然显示 `finalizing`,不算轮到你,下一项也不会开始。为了让看板知道这一点,任务简报要求收尾 Agent 这样运行每一条测试:

```bash
herdr-scrum --board demo item finalize test S-1 --token ... -- cargo test
```

这个命令的输出和退出码就是测试的输出和退出码。

- 测试结束后,收尾 Agent 有一分钟接着做;到那时仍然停着,才算停下。测试的进程被杀,或者随电脑重启而中断,也算测试结束。
- 收尾 Agent 停在审批上或者已经不在时,即使测试还在运行,也马上让出位置。它只是在标签页里写了一个问题时,要等测试结束才会发现。
- 只有这样运行的测试,以及这个工作项的 [`item check`](#item-check) 才算。收尾 Agent 或测试留在后台的服务器不会让队列等下去。一条测试超过 `[agent_tests] max_mins`(默认 60 分钟,见[Agent 在后台等的命令](working-with-agents.zh-CN.md#item-test))也不再算:看板像上面说的那样通知你,测试本身继续运行。

## 自动审核(Automatic Review)

在 `[review]` 里设置 `auto = true`(只对一个看板启用时写在 `[boards.<slug>.review]` 里),工作项从报告完工到等你接受之间就不用你操心。工作项移到 Review 时,不管是 Agent 提交[完工报告](#完工报告completion-report)还是你自己移动,都会依次:

1. 在 Herdr 里单独的标签页中运行完成定义的校验,你可以看着它们跑。没有校验命令或 `enforce = "off"` 时跳过这一步。
2. 请审核者(`[review] agent`,或者[兜底的 Agent](#fallback))审核,与 `item review start` 相同。有校验失败时,`enforce = "warn"` 把结果写进审核简报,由审核者判断;`block` 不经审核直接退回。
3. 审核通过后,工作项留在 Review 等你接受,值得以后处理的问题记为[遗留事项](#遗留事项follow-up);开启 `auto_done` 时则[自动接受](#自动接受automatic-acceptance)。审核驳回时,工作项带着审核者的备注退回[返工](#返工rework),下次报告完工时从头再来。

需要你处理时,它会停下,把工作项留在 Review。卡片显示「⚠ 需要你处理」,`item show` 和详情顶部说明原因;`notifications.enabled` 开启时[通知你一次](facilitator-and-notifications.zh-CN.md#通知)。这些情况会停下:

- 没有通过,或者[不改代码就无法合并](#unmerged),而且已经连续自动退回了 `max_rework` 次(默认 2;0 表示从不自动退回)。你自己用 `item rework` 退回之后重新计数。
- 返工后没有新提交就又报告完工。同样的内容不会再审一次。`worktree` 以外的模式不要求 Agent 提交,所以那里有未提交的改动也算新内容。
- 审核者没有给出结论就退出或停下。除非是[额度用完](#fallback),或者看板查看时额度已经恢复,否则不会另请一个;这不算一次返工。如果它只是有问题要问,回答它即可:之后给出的结论仍然有效。你也可以不等它,直接退回、接受或重新请人审核:原来那轮审核随即取消,迟到的结论不再起作用。
- 校验被中断、审核者启动不了,或工作项退不回去,例如它的 Agent 正在等待审批(Waiting for Approval)。
- 工作项的分支[没有 worktree](#gone-worktree)。用原因里的命令把它开回来,然后自己审核、接受或退回,也可以再报告一次完工,从头开始。
- 审核者[启动时要你确认](working-with-agents.zh-CN.md#agent-启动时要你确认)。这时卡片会直接说明:「⚠ codex 在 demo 等你确认：先按 f，再按 v」(这是默认按键;改了 `[keys]` 就显示新按键,没有绑定时把动作写明为`未绑定`)。

其他细节:

- Agent 没有报告、只是停下的工作项不会自动处理,因为它可能只是有问题要问。
- <a id="reviewer-tests"></a>审核者在后台启动测试,结束这一轮、等测试跑完,不算停下,工作项仍然在审核中。为此,任务简报要求它用 `item review test S-1 --token ... -- cargo test` 运行每一条测试。规则和[收尾 Agent 的测试](#finalizer-tests)相同:测试结束后有一分钟接着做,一条测试最多算 `[agent_tests] max_mins`(默认 60 分钟),停在审批上或者已经不在的审核者马上需要你处理。
- Agent 或审核者所在的沙箱可能访问不到 Herdr。这时由下一次同步接着做,事件钩子、TUI 和 `sync` 都会同步。
- 中途有进程被杀或电脑重启时,下一次同步从已经做到的地方接着做;Agent 的报告已经记下、后面还什么都没有开始时也一样。已经在工作的审核者继续审核,它的结论照样有效,所以同一个提交不会审两次。只有无法确定有没有审核者时,才需要你处理。
- <a id="reported-during-a-merge"></a>工作项正在合并时,它的 Agent 可能会再报告一次。这时不会开始审核,因为检出由收尾 Agent 独用;Agent 会得到提示:自动审核在合并之后再查看有没有新提交。
  - 有新提交时,它们不会被合并,不管工作项是你接受的还是 `auto_done` 接受的:`finish` 会失败,并写明是哪些提交。收尾 Agent 结束之后,工作项带着这些提交重新校验和审核,然后照常接受。这次合并失败不会通知你。
  - 报告什么时候到都一样。还没有报告的新提交,`finish` 也会拒绝。这时会通知你,你看过之后可以重新接受;Agent 先报告时,则会审核它们。
  - 新提交甚至可能在 `finish` 运行期间才出现。接受过的内容这时如果已经进入基础分支,就留在那里;工作项不会变成 Done,而是为剩下的内容留在 Review。worktree 也已经移除时,原因里有把它恢复回来的命令。
  - 没有新提交时,例如 Agent 只是更正了总结,合并照常进行,就像没有报告过一样。
  - 你取消合并时,审核要等收尾 Agent 停下或者退出之后才开始;Agent 在取消之后才报告的也一样。你在那之前重新接受工作项,就连同报告的内容一起接受了。
  - 工作项因为无法合并而[退回给它的 Agent](#unmerged) 时,等它下次报告之后再审核。
- 标签页用完自动关闭;有校验失败或其他步骤出错的会一直开着,直到工作项离开 Review 或重新报告完工。
- 校验正在运行或者[在排队](#校验队列check-queue)的工作项不能接受,除非在 CLI 中加 `--force`。标签页在校验结束前被关掉时,卡片显示「校验被中断」。
- 你自己用 `item review start` 请的审核者驳回后,由你决定下一步;它停下时也一样,即使是因为额度用完。
- 同时开启 `auto_done` 时,审核通过的工作项也不用等你,见[自动接受](#自动接受automatic-acceptance)。
- `doctor` 会列出开着自动审核、却没有可运行的完成定义校验的看板。已归档的看板和从其他机器加入的看板不算。

<a id="item-check"></a>`item check S-1` 在你自己的终端里运行校验,`auto` 没开也能用,有校验失败时以错误退出。工作项要处于 In Progress 或 Review:

- 有一条校验没通过(超时或者没能运行也算)就会停下,后面的校验不运行。输出会写明哪几条没有运行、是被哪一条挡下的,并给出加 `--all` 的命令:加 `--all` 时没通过也跑完全部,一次看到所有失败。没有运行的校验没有结果:不算通过也不算失败,`item show` 和详情里照旧显示为未验证 `[ ]`,`item show --json` 里 `check_passed` 是 `null`; `item check --json` 用 `not_run` 列出它们。命令最后一行和历史里的总数也包括它们,历史最后写明有几条没有运行,例如 `完成定义的校验通过 2/6，提交 1a2b3c4；未通过：clippy；3 条没有运行`。全部运行过的,文字和以前一样。
- 看板自己运行的校验每次都跑完全部,好让工作项一次带着全部原因退回给 Agent:包括自动审核运行的(`item check KEY --round ID`)和接受工作项时补做的。
- `worktree` 模式的[任务简报](working-with-agents.zh-CN.md#任务简报)会让 Agent 在最后一次提交之后运行一次。之后报告完工时,只运行在这个提交上还没有通过的校验;全部通过时直接请审核者。
- 结果对应到提交。检出里有未提交的改动(包括新文件)时,命令会说明这次的结果在报告后不算数。
- 设置了上限时,它可能要先在[校验队列](#校验队列check-queue)里等,并说明前面还有几项。
- 命令还在运行时 Agent 就报告完工,自动审核会等这一次的结果,不会再开始一次。它在结束前被中断时,校验会在标签页里重新运行。报告的是另一个提交时,等当前这次停下后再为它运行。
- 命令运行期间工作项被移走,或者报告了另一个提交时,这一次没有结果。即使校验都通过了,命令也以错误退出,并说明原因和下一步该做什么。
- 在 Review 中,结果不会触发后续动作;只有自动审核还在等校验结果时,它才会用你这次的结果继续。
- 工作项只是因为它的 Agent 要运行这条命令而等待你批准才 Blocked 时,校验照常进行,工作项回到 In Progress,徽章也马上更新。

## 自动接受(Automatic Acceptance)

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

这意味着没有人看过的改动也会进入基础分支;理由和代价见 [ADR 0003](adr/0003-an-approval-can-accept-and-merge.md)。[推送](#推送已合并的工作)和启动下一个工作项仍由你来做。`doctor` 会列出哪些看板开启了它。

- 只接受审核过的内容。审核之后有新提交,或检出里有未提交的改动时,工作项留下来等你;收尾 Agent 也只能添加与基础分支的合并提交。`shared` 和 `per-item` 模式下工作项共用一个检出,其他工作项未提交的改动也算在内;`worktree` 模式没有这个问题。新文件也算改动,不管 `status.showUntrackedFiles` 怎么设置。仓库还没有任何提交时,工作项总是留下来等你。在[合并队列](#一次只合并一项)里等候的工作项,轮到时会再检查一次;有变化就留在 Review,并说明原因。
- 工作项依赖的其他工作项还没有完成时,它也留下来等你。按 `d` 不检查这一点,要不要先接受它由你决定。
- <a id="unmerged"></a>不改工作项的代码就无法合并时,它会自动退回给原来的 Agent [返工](#返工rework),原因就是收尾 Agent 的备注。这包括两种情况:和基础分支合在一起后测试不通过,或者冲突的解决方式不明确。Agent 先把基础分支合入工作项的分支,再解决问题;报告完工后照常校验、审核、自动接受和合并。这需要 `auto = true`,并且和审核驳回共用 `max_rework` 的次数。
- 不能接受、因为其他原因(例如没有权限)合并失败,或收尾 Agent [没有结果就停下](#收尾-agent-没有结果就停下)时,工作项留在 Review,并[通知你一次](facilitator-and-notifications.zh-CN.md#通知),说明原因。它不会重试,由你用 `d`、`w` 或重新审核继续。
- 你的操作优先。在自动接受之前,你可以自己接受或退回,也可以用 `item review cancel` 让它留在 Review。由 `auto_done` 接受的工作项排队等待合并时也一样;你自己接受的,要[用 `item finalize cancel`](#一次只合并一项)。在看板上都是按 `d` 再按 `c`。收尾 Agent 启动之后,`item review cancel` 会报错,要用 `item finalize cancel` 阻止合并。合并失败后,在工作项退回给 Agent 之前,你同样可以这样做。`auto` 开启时,再次报告完工会重新审核;正在合并时,则[在合并之后](#reported-during-a-merge)审核。
- 开启 `auto_done` 之前就已通过的工作项,仍由你接受。
- `auto` 关闭时,它对你用 `v` 或 `item review start` 发起的审核生效。
- 和其他步骤一样,它在 Herdr 标签页里运行。审核者的沙箱访问不到 Herdr 时,由下一次同步打开标签页。
- 历史(`auto_accepted`)、`item show` 和详情会写明工作项是自动接受的,以及审核通过的是哪个提交。

## 推送已合并的工作

合并后的工作只在这台电脑的基础分支里。看板和 Agent 都不会自己推送,理由见 [ADR 0007](adr/0007-a-human-confirms-every-push.md)。想把它送到 GitHub 或其他远程仓库时,[在看板上](#在看板上推送)按 `>`,或者运行:

```bash
herdr-scrum push             # 显示那边还缺什么,问一次,然后推送
herdr-scrum push --dry-run   # 只显示
herdr-scrum push --yes       # 不问
```

它先问远程仓库分支在哪个提交,再列出那边缺多少个提交、其中包括哪些工作项、推送到哪个远程的哪个分支:

```text
board: my-repo
from:  main, at 80fc2be
to:    main on origin (github.com:me/my-repo.git), at 1a2b3c4 there

5 commits, with the work of 2 items:
  S-12 Retry failed uploads
  S-14 Show the order number

Push 5 commits to origin/main? [y/N]
```

- 推送的正好是它显示的那个提交。你看的时候又合并进来的留在这里,输出的最后会说明还有多少。标签不会一起推送。
- 绝不强制推送。远程有基础分支没有的提交时,什么都不推送,并给出合并它们的命令;它自己不会去合并。
- 推送到哪里由 Git 的设置决定:基础分支的 `pushRemote`,或者它的上游分支。都没有设置时,给出设置的命令。
- 远程仓库设置了 `pushurl` 时,向那个推送地址询问分支在哪里,不是向获取地址询问。Git 会推送到它所有的推送地址;有多个时,以第一个为准,输出里会写明。
- 远程分支有基础分支没有的提交时,给出的合并命令使用询问过的地址。`ssh` 地址(例如 `git@host:path` 或 `ssh://git@host/path`)里的用户名留在命令里,因为远程仓库需要它;其他地址(例如 `https`)里的用户名和密码不会显示。
- 你的 `pre-push` 钩子照常运行。你能看到它的输出,它也可以拒绝推送。
- 没有终端时(例如在脚本里),只有加上 `--yes` 才推送。Agent 只有在你要求推送时才能运行它。
- 只能在看板的[主机](machines.zh-CN.md#共享看板)上使用。

你自己动手合并的分支,工作项也会列出来。用 squash 合并的认不出来,但提交数仍然算上。每个工作项的历史会记下谁在什么时候把它推送到哪个分支、哪个提交。脚本可以用 `--json` 得到同样的内容:`pushed` 说明有没有推送,`left` 是这期间又合并进来的。

<a id="push-password"></a>Git 不会问密码,所以这条命令不会一直等一个没有人给的回答。`ssh` 密钥有口令时,先运行 `ssh-add`。`https` 地址请让[凭据助手](https://git-scm.com/docs/gitcredentials)保存密码,或者在终端里运行 `GIT_TERMINAL_PROMPT=1 herdr-scrum push`。你设置过 `GIT_SSH_COMMAND`、`GIT_SSH` 或 `core.sshCommand` 时,就按你的设置来。远程仓库有一分钟的时间回答,推送连同钩子最多 30 分钟。失败时你会看到 Git 的原话;地址里如果有用户名和密码,它们不会显示出来。只有在 Git 无法登录时才会附上关于密码的建议。`pre-push` 钩子或远程仓库拒绝推送时,只显示 Git 的原话。为了区分这两种情况,Git 以状态 128 结束时,herdr-scrum 会用英文(`LC_ALL=C`)加上 `--dry-run --no-verify` 再问 Git 一次:这一次不会送达任何内容,也不会运行你的钩子;真正推送时的钩子看到的环境与平时一样。

### 在看板上推送

标题栏的下边框写着还有多少没有推送,例如`3 项未推送 (>)`;其中没有工作项时,写提交数。这个数来自这台电脑上的 Git 对远程仓库的了解,不会去问远程仓库,并且按 `herdr-scrum push` 询问的同一个地址来算:远程仓库设置了 `pushurl` 时,就是第一个推送地址。所以你在另一台电脑上推送过以后,要等下一次询问或 `git fetch` 之后它才准确。询问只会更新 `refs/remotes/` 下面的远程分支:你让 Git 把分支获取到标签或别的位置时,那里保持原样。推送地址和获取地址不同时,询问或推送了解到的推送地址状态保存在 `refs/scrum/pushed/` 下面,从获取地址执行的 `git fetch` 不会改动它。询问发现推送地址上还没有这个分支时,也会记下这一点;这时基础分支上已合并的提交都算作未推送。记下的内容不含密码,而且按命令里称呼的地址来区分:SSH 地址的用户名也算地址的一部分,所以只换用户名时旧的数量会隐藏,直到向新地址询问过。在询问或推送了解到推送地址上的分支在哪里之前,不显示这个数,而不是按获取地址来算。Git 的设置没有说明推送到哪里时,以及在[另一台机器的看板](machines.zh-CN.md#在另一台机器上打开看板)上,也不显示这个数。

按 `>` 或点它一下。看板先问远程仓库缺什么,然后显示和命令一样的内容:推送到哪里、多少个提交、哪些工作项。选中的是**取消**,所以按 `Enter` 不会推送。要推送时按 `y`,或者用 `Tab` 选中**推送**再按 `Enter`。没有键盘时点两下**推送**:第一下选中它,第二下不用赶时间。

内容放不下时,上边框里有四个按钮:`[ ▲ ]` 和 `[ ▼ ]` 每点一下翻一页,`[▲▲]` 回到开头,`[▼▼]` 跳到末尾。PageUp/PageDown 和 Home/End 的作用相同,`↑`/`↓` 和滚轮按行滚动。

失败的原因在右边框上还有滚动条:点它的中间,就到内容的中间;内容很长时,边框用百分比写出位置。在同一个地方每再点一下,就朝滚动条的下一格前进十分之一。

推送在后台进行,期间看板照常使用;关掉看板或它的窗格,推送也会做完。这时标题栏写着`推送中…`,结果显示在各列上方的那一行。推送结束时如果推送窗口还开着,它就留着并显示结果:推送了多少个提交、推到了哪里,以及期间合并的内容是否还没有推送;没有剩余时会写明远程已有全部已合并的内容。失败时它也留着,显示完整的原因,和在失败后按 `>` 打开的一样。按 `Esc` 或 `Enter`,或者点一下**关闭**,都能关掉它。如果有多个看板窗口都开着它,每个都会显示同样的结果或失败原因,一个窗口关掉以后,另一个仍然显示。失败后标题栏写着`推送失败`:按 `>` 或点一下那里,可以看到完整的原因,包括 Git 和你的 `pre-push` 钩子的全部输出,多长都不省略。它保留到你关掉原因或重试为止。**重试**会重新询问远程仓库,由你再确认一次它现在缺的内容。关掉原因以后,标题栏又显示数目。

上面的规则在这里同样有效。看板在屏幕上时,没有办法问你密码:Git 需要密码时,请[让它保存下来](#push-password),或者改用命令。

## 遗留事项(Follow-up)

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
