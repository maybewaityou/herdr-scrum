//! TUI translations, chosen once before the first draw.

use crate::domain::{ItemFinalize, Message, Status};

/// Localized label for a status, for use in TUI messages.
pub fn status_label(status: Status) -> &'static str {
    tr(status.label())
}

/// Fill `{}` placeholders in a translated template, left to right.
pub fn fill(template: &'static str, values: &[impl AsRef<str>]) -> String {
    // In one pass: a value, such as a command, may contain `{}` itself.
    let mut parts = tr(template).split("{}");
    let mut output = parts.next().unwrap_or_default().to_string();
    let mut values = values.iter();
    for part in parts {
        output.push_str(values.next().map_or("{}", AsRef::as_ref));
        output.push_str(part);
    }
    output
}

/// A message from the service, in the language of the TUI.
pub fn translate(message: &Message) -> String {
    fill(message.template, &message.values)
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum Locale {
    En,
    Zh,
}

static LOCALE: std::sync::OnceLock<Locale> = std::sync::OnceLock::new();

/// Select the TUI language once, before the first draw.
pub fn set_locale(name: &str) {
    let locale = match name.trim().to_ascii_lowercase().as_str() {
        "zh" | "zh-cn" | "zh_cn" | "chinese" => Locale::Zh,
        _ => Locale::En,
    };
    let _ = LOCALE.set(locale);
}

pub(super) fn locale() -> Locale {
    #[cfg(test)]
    if let Some(locale) = TEST_LOCALE.get() {
        return locale;
    }
    *LOCALE.get_or_init(|| Locale::En)
}

#[cfg(test)]
thread_local! {
    /// The language of one test: `LOCALE` is shared by all of them.
    pub(super) static TEST_LOCALE: std::cell::Cell<Option<Locale>> =
        const { std::cell::Cell::new(None) };
}

/// Do something with the TUI in Chinese, for tests outside of the drawing.
#[cfg(test)]
pub fn in_chinese<T>(run: impl FnOnce() -> T) -> T {
    let before = TEST_LOCALE.replace(Some(Locale::Zh));
    let result = run();
    TEST_LOCALE.set(before);
    result
}

/// Translate a fixed TUI string. Unknown strings fall back to English.
pub fn tr(text: &'static str) -> &'static str {
    if locale() == Locale::En {
        return text;
    }
    match text {
        // Statuses
        "Backlog" => "待办",
        "Ready" => "就绪",
        "In Progress" => "进行中",
        "Blocked" => "阻塞",
        "Review" => "评审",
        "Done" => "完成",
        "Cancelled" => "已取消",
        "Archived" => "已归档",
        "backlog" => "待办",
        // Footer
        "Navigate" => "导航",
        "Details" => "详情",
        "Full details" => "完整详情",
        "New" => "新建",
        "Move" => "移动",
        "Start" => "启动",
        "Focus" => "跳转",
        "Prompt" => "消息",
        "Filter" => "过滤",
        "Reload" => "刷新",
        "Help" => "帮助",
        "Quit" => "退出",
        "Edit" => "编辑",
        "Changes" => "改动",
        "Agent review" => "审核",
        "Accept" => "接受",
        "Archive" => "归档",
        "Restore" => "恢复",
        "Clear" => "清除标记",
        "Clear filter" => "清除过滤",
        "Clear marks, filter" => "先清除标记，再清除过滤",
        // Help titles
        "Items" => "工作项",
        "Sprints & reports" => "冲刺与报告",
        "General" => "通用",
        "Planner (G)" => "规划器 (G)",
        "Planner preview" => "规划预览",
        "Standup (t)" => "站会 (t)",
        "Details (Enter)" => "详情 (Enter)",
        "Forms & pickers" => "表单与选择器",
        "Filter mode (/)" => "过滤模式 (/)",
        // Help descriptions
        "previous / next column" => "上一列 / 下一列",
        "next / previous item" => "下一项 / 上一项",
        "full details (read-only)" => "完整详情(只读)",
        "show / hide details" => "显示 / 隐藏详情",
        "scroll details (when shown)" => "滚动详情(显示时)",
        "details top / bottom (when shown)" => "详情顶部 / 底部(显示时)",
        "toggle Cancelled column" => "切换已取消列",
        "toggle Archived column" => "切换已归档列",
        "filter items" => "过滤工作项",
        "clear filter" => "清除过滤",
        "new item" => "新建工作项",
        "edit item in $EDITOR" => "在 $EDITOR 中编辑",
        "move item (or marked items)" => "移动工作项(或已标记项)",
        "mark / unmark for batch actions" => "标记/取消标记以批量操作",
        "archive / restore marked items" => "归档/恢复已标记项",
        "move within the priority group" => "在同一优先级组内移动",
        "start Ready item (or marked items), one agent each" => {
            "启动 Ready 项(或已标记项),每项一个 Agent"
        }
        "prompt the item's linked agent" => "向已关联 Agent 发送消息",
        "mark Done (human confirm)" => "标记完成(需人工确认)",
        "mark Done (human confirm; runs finalize when configured)" => {
            "标记完成(需人工确认;配置 finalize 时先合并并清理)"
        }
        "block (reason) / unblock (note)" => "阻塞(原因)/解除(备注)",
        "rename item" => "重命名工作项",
        "link workspace/tab/pane/agent / unlink" => "关联工作区/标签页/窗格/Agent / 解除",
        "jump to the item's agent, tab or worktree" => "跳到工作项的 Agent、标签页或 worktree",
        "plan selected item" => "把选中项加入冲刺",
        "start or plan a sprint" => "开始或计划冲刺",
        "edit the active sprint, or the viewed one" => "编辑活跃冲刺,或正在查看的冲刺",
        "close sprint" => "关闭冲刺",
        "Confirm archive" => "确认归档",
        "Confirm archiving the marked items?" => "确认归档已标记项?",
        "{} already in the flow: {}" => "{} 个已进入流程:{}",
        "Archiving removes them from sprint stats (remaining, WIP, carryover)." => {
            "归档会使它们退出冲刺统计(剩余点数、WIP、结转)。"
        }
        "Cancel and set a final status (Done / Cancelled) instead." => {
            "请取消并先设置终态(Done / Cancelled)。"
        }
        "[y] archive   [n] cancel" => "[y] 归档   [n] 取消",
        "archive cancelled · marks kept" => "已取消归档 · 标记保留",
        "view current work, all items or one sprint" => "查看当前工作、全部工作项或某个冲刺",
        "request an independent agent review" => "请求独立的 Agent 审核",
        "show the item's changes in a pane" => "在窗格中查看工作项的改动",
        "starting" => "启动中",
        "copying ignored files ({})" => "正在复制被忽略的文件（{}）",
        "running setup" => "正在运行 setup",
        "reviewing" => "审核中",
        "returning" => "退回中",
        "return Review item for rework, with the reason" => "附上原因，把 Review 项退回返工",
        "agent approved" => "Agent 已通过",
        "Definition of Done" => "完成定义",
        "Sprint Goal" => "冲刺目标",
        "overdue {}d · X to close" => "已超期 {} 天 · 按 X 关闭",
        "New version · press {} and reopen the board" => "有新版本 · 按 {} 退出后重新打开看板",
        "New version: {}, then reopen" => "有新版本：按 {} 后重新打开",
        "New: {}, then reopen" => "新版：按 {} 后重开",
        "New: {}, reopen" => "新版：{} 后重开",
        "scope" => "范围",
        "not ready" => "未就绪",
        "Sprint Review" => "冲刺评审",
        "feedback" => "反馈",
        "Enter add · Esc cancel" => "Enter 添加 · Esc 取消",
        "a add feedback · w write docs/review · r refresh · Esc close" => {
            "a 添加反馈 · w 写入 docs/review · r 刷新 · Esc 关闭"
        }
        "Retrospective" => "回顾",
        "Action items" => "行动项",
        "{} exists: [y] overwrite  [k] keep, counts as held  [n] cancel" => {
            "{} 已存在：[y] 覆盖  [k] 保留，记为已召开  [n] 取消"
        }
        "d drafts the notes with the planner · e lets you write them" => {
            "按 d 让规划器起草笔记 · 按 e 自己写"
        }
        "the actions marked [x] go into the Product Backlog when you write" => {
            "写入文档时，标记 [x] 的行动项会进入 Product Backlog"
        }
        "the planner is drafting… you can close this meanwhile" => {
            "规划器正在起草…期间可以关闭这个窗口"
        }
        "↑/↓ scroll · d draft · e edit · Tab/Space actions · w write · Esc close" => {
            "↑/↓ 滚动 · d 起草 · e 编辑 · Tab/空格 选行动项 · w 写入 · Esc 关闭"
        }
        "{} is closed. Hold its Sprint Review now?" => "{} 已关闭。现在整理冲刺评审吗？",
        "It covers the Increment, and feedback goes into the Product Backlog." => {
            "内容是本冲刺的增量；收到的反馈会进入 Product Backlog。"
        }
        "[y] Sprint Review   [s] skip to the Retrospective   [n] later" => {
            "[y] 整理评审   [s] 跳过，直接整理回顾   [n] 以后再说"
        }
        "Go on with the Retrospective of {}?" => "接着整理 {} 的回顾吗？",
        "It covers what was returned or blocked, and the time in each stage." => {
            "内容包括退回、阻塞和各阶段耗时。"
        }
        "[y] Retrospective   [n] later" => "[y] 整理回顾   [n] 以后再说",
        "I and T open them at any time." => "随时可以按 I 打开评审，按 T 打开回顾。",
        "later: I opens the Sprint Review, T the Retrospective" => {
            "以后再说：按 I 打开冲刺评审，按 T 打开回顾"
        }
        "retrospective closed" => "已关闭回顾",
        "retrospective closed · T brings the notes back until you quit" => {
            "已关闭回顾 · 退出看板前按 T 可恢复未写入的笔记"
        }
        "retrospective refreshed" => "已刷新回顾",
        "Edit the notes. Mark an action with [x] to put it into the Product Backlog." => {
            "请修改笔记。把行动项标记为 [x]，它就会进入 Product Backlog。"
        }
        "notes updated · w writes the document" => "笔记已更新 · 按 w 写入文档",
        "draft added · Tab/Space choose actions · e edit · w write" => {
            "已加入草稿 · Tab/空格 选行动项 · e 编辑 · w 写入"
        }
        "the draft of the retrospective is ready · T to open it" => "回顾草稿已就绪 · 按 T 打开",
        "draft failed" => "起草失败",
        "edit the draft first, then press w again" => "请先修改草稿，再按一次 w",
        "not written: the board has no repository root" => "未写入：看板没有仓库根目录",
        "wrote {}" => "已写入 {}",
        "added to the Product Backlog: {}" => "已加入 Product Backlog：{}",
        "the document stays as it is and counts as held" => "文档保持原样，已记为召开",
        "Sprint Goal progress" => "冲刺目标进度",
        "  goal items: {}/{} done" => "  目标项：已完成 {}/{}",
        "Open goal items" => "未完成的目标项",
        "goal items: {}/{} done" => "目标项：已完成 {}/{}",
        "met" => "已达成",
        "partially met" => "部分达成",
        "not met" => "未达成",
        "not recorded" => "未记录",
        "Goal outcome" => "目标达成",
        "change" => "切换",
        "DoD" => "完成定义",
        "accepting runs the checks not yet passed on this commit" => {
            "接受时会运行在当前提交上尚未通过的校验"
        }
        "the checks are running; accept once they are done" => "校验正在运行；请等它们结束后再接受",
        "checking" => "校验中",
        "checks passed" => "校验已通过",
        "checks failed" => "校验未通过",
        "checks interrupted" => "校验被中断",
        "the next sync starts them" => "由下一次同步启动",
        "Automatic Review" => "自动审核",
        "starting a Reviewer" => "正在启动审核者",
        "returning for Rework" => "正在退回返工",
        "accepting" => "正在接受",
        "needs you" => "需要你处理",
        "the next sync does it" => "由下一次同步完成",
        "reported without a new commit since the Rework" => "返工后没有新提交就报告了完工",
        "no automatic Rework left; {}" => "自动返工次数已用完；{}",
        "{} ended without a verdict" => "{} 没有给出结论就结束了",
        "the DoD checks have no result: {}" => "完成定义的校验没有结果：{}",
        "DoD checks failed: {}" => "完成定义的校验未通过：{}",
        "{} rejected it: {}" => "{} 驳回：{}",
        "{} rejected it" => "{} 已驳回",
        "cannot start a Reviewer: {}" => "无法启动审核者：{}",
        "the Developer Agent {} is Waiting for Approval in {}; \
         answer it (`f` on the board), then start the item again (`s`)" => {
            "实现 Agent {} 正在 {} 等待你确认；请先回答它（看板上按 `f`），再重新启动工作项（`s`）"
        }
        "the Developer Agent {} is Waiting for Approval in {}; \
         answer it (`f` on the board), then return the item again (`w`)" => {
            "实现 Agent {} 正在 {} 等待你确认；请先回答它（看板上按 `f`），再重新退回工作项（`w`）"
        }
        "the Reviewer {} is Waiting for Approval in {}; \
         answer it (`f` on the board), then start the review again (`v`)" => {
            "审核者 {} 正在 {} 等待你确认；请先回答它（看板上按 `f`），再重新开始审核（`v`）"
        }
        "the Finalizer {} is Waiting for Approval in {}; \
         answer it (`f` on the board), then accept the item again (`d`)" => {
            "Finalizer {} 正在 {} 等待你确认；请先回答它（看板上按 `f`），再重新接受工作项（`d`）"
        }
        "{} waits for you in {}: f, then {}" => "{} 在 {} 等你确认：先按 f，再按 {}",
        "starting a Reviewer was interrupted" => "启动审核者时被中断",
        "returning it for Rework was interrupted" => "退回返工时被中断",
        "approved, but it could not be accepted: {}" => "已通过，但无法接受：{}",
        "accepting it was interrupted" => "接受时被中断",
        "its checkout is not at the reviewed commit {} any more" => {
            "检出目录已不在审核过的提交 {} 上"
        }
        "its checkout has uncommitted changes" => "检出目录里有未提交的改动",
        "it is not known which commit was reviewed" => "不知道审核的是哪个提交",
        "it was reported again after its review" => "审核之后又报告了完工",
        "it depends on unfinished items: {}" => "它依赖的工作项还没有完成：{}",
        "the merge failed: {}" => "合并失败：{}",
        "it does not meet the Definition of Done: {}" => "不满足完成定义：{}",
        "tab {}" => "标签页 {}",
        "commit {}" => "提交 {}",
        "they were stopped before the end" => "结束前被停止",
        "their tab never ran them" => "标签页一直没有运行它们",
        "serves the Sprint Goal" => "服务于冲刺目标",
        "Agent review approved; verify the acceptance criteria." => {
            "Agent 审核已通过；请核对验收标准。"
        }
        "Agent reported completion; verify the acceptance criteria." => {
            "Agent 报告已完成；请核对验收标准。"
        }
        "The agent stopped without a report; verify the acceptance criteria." => {
            "Agent 没有报告完工就停下了；请核对验收标准。"
        }
        "Verify the acceptance criteria." => "请核对验收标准。",
        "Completion Report" => "完工报告",
        "no report" => "未报告完工",
        "none; the agent stopped without reporting completion" => {
            "没有；Agent 没有报告完工就停下了"
        }
        "agent rejected" => "Agent 已驳回",
        "review cancelled" => "审核已取消",
        "review" => "审核",
        "finalizing" => "收尾中",
        "finalized" => "已完成合并与清理",
        "finalize failed" => "收尾失败",
        "finalize cancelled" => "收尾已取消",
        "Finalizer" => "收尾 Agent",
        ItemFinalize::STOPPED => {
            "{} 没有给出结果就停下了；请到它的标签页里答复，或者重新接受、退回工作项"
        }
        "daily standup" => "每日站会",
        "burndown for the active/closed sprint" => "活跃/最近关闭冲刺的燃尽图",
        "cumulative flow for the active/closed sprint" => "活跃/最近关闭冲刺的累积流图",
        "swimlanes by kind/label/agent" => "按类型/标签/Agent 的泳道图",
        "sprint review: increment + feedback" => "冲刺评审:增量与反馈",
        "retrospective: what happened + your notes" => "回顾:冲刺数据与你的笔记",
        "Sprint Review (I)" => "冲刺评审 (I)",
        "Retrospective (T)" => "回顾 (T)",
        "add feedback to the Product Backlog" => "把反馈加入 Product Backlog",
        "write docs/review, counts as held" => "写入 docs/review,记为已召开",
        "draft the notes with the planner" => "让规划器起草笔记",
        "edit the notes in $EDITOR" => "在 $EDITOR 中编辑笔记",
        "next / previous action" => "下一个 / 上一个行动项",
        "select the action for the Product Backlog" => "选中行动项,放入 Product Backlog",
        "write docs/retro, counts as held" => "写入 docs/retro,记为已召开",
        "requirements → sprint planner" => "需求 → 冲刺规划器",
        "reload board" => "刷新看板",
        "undo the last single-item move" => "撤销上一次单项移动",
        "toggle this help" => "显示/隐藏帮助",
        "clear the marks, then the filter, then quit" => "先清除标记，再清除过滤，都没有时退出",
        "quit" => "退出",
        "send message" => "发送消息",
        "generate sprint plan" => "生成冲刺计划",
        "clear conversation" => "清空对话",
        "scroll transcript" => "滚动对话记录",
        "close planner" => "关闭规划器",
        "accept plan and create sprint" => "接受计划并创建冲刺",
        "close preview" => "关闭预览",
        "scroll" => "滚动",
        "refresh" => "刷新",
        "write Markdown" => "写入 Markdown",
        "close" => "关闭",
        "scroll faster" => "快速滚动",
        "top / bottom" => "顶部 / 底部",
        "next / previous field" => "下一字段 / 上一字段",
        "choose option" => "选择选项",
        "open / select / confirm" => "打开 / 选择 / 确认",
        "cycle option" => "循环选项",
        "cancel" => "取消",
        "filter by key, title, agent, label, description, ref" => {
            "按键、标题、Agent、标签、描述、外部引用过滤"
        }
        "delete character / clear" => "删除字符 / 清空",
        "end the input, keep the filter" => "结束输入，保留过滤",
        // Form labels
        "Title" => "标题",
        "Kind" => "类型",
        "Priority" => "优先级",
        "Sprint" => "冲刺",
        "Points" => "点数",
        "Labels" => "标签",
        "Description" => "描述",
        "Acceptance" => "验收",
        "Acceptance criteria" => "验收标准",
        "Dry run" => "试运行",
        "Workspace" => "工作区",
        "Tab" => "标签页",
        "Pane" => "窗格",
        "Days" => "天数",
        "Goal" => "目标",
        "Mode" => "模式",
        "Name" => "名称",
        // Details
        "Meta" => "元信息",
        "History" => "历史",
        "sprint" => "冲刺",
        "labels" => "标签",
        "external_ref" => "外部引用",
        "link" => "关联",
        "base branch" => "基础分支",
        "accepted" => "接受",
        "automatically" => "自动",
        "created" => "创建",
        "updated" => "更新",
        "completed" => "完成时间",
        // Burndown
        "Burndown" => "燃尽图",
        "Cumulative flow" => "累积流图",
        "Swimlanes" => "泳道图",
        "by kind" => "按类型",
        "by label" => "按标签",
        "by agent" => "按 Agent",
        "unlabeled" => "未标记",
        "unassigned" => "未分配",
        "No items to show." => "没有可显示的工作项。",
        "Swimlanes need a wider window." => "窗口太窄,无法显示泳道图。",
        "No status history yet. Items appear once they are in the sprint." => {
            "尚无状态历史。工作项进入冲刺后才会出现。"
        }
        "capacity" => "容量",
        "remaining" => "剩余",
        "Remaining" => "剩余",
        "ideal" => "理想",
        "No snapshots recorded. Run `herdr-scrum report snapshot` while the sprint is active." => {
            "尚无快照。请在冲刺进行时运行 `herdr-scrum report snapshot`。"
        }
        // Overlay titles and buttons
        "New item" => "新建工作项",
        "Start sprint" => "开始冲刺",
        "Plan sprint" => "计划冲刺",
        "Confirm Done" => "确认完成",
        "Rename board" => "重命名看板",
        "Edit sprint" => "编辑冲刺",
        "Close sprint" => "关闭冲刺",
        "Unlink" => "解除关联",
        "Help · key bindings" => "帮助 · 键位",
        "Sprint plan preview · y create · n back" => "冲刺计划预览 · y 创建 · n 返回",
        "Sprint history" => "冲刺历史",
        "Standup" => "站会",
        "Block" => "阻塞",
        "Unblock" => "解除阻塞",
        "Link" => "关联",
        "read-only" => "只读",
        "Enter view · Esc close" => "Enter 查看 · Esc 关闭",
        "Message:" => "消息:",
        "Message" => "消息",
        "Message · planner is thinking…" => "消息 · 规划器思考中…",
        "You: " => "你: ",
        "Planner: " => "规划器: ",
        "Unlink {}?" => "解除 {} 的关联?",
        "Move {} marked item(s)" => "移动 {} 个标记项",
        "Start {} marked item(s)" => "启动 {} 个标记项",
        "Dry run prompt · ↑/↓ scroll · Esc close" => "试运行简报 · ↑/↓ 滚动 · Esc 关闭",
        "This clears workspace, pane and agent." => "这会清除工作区、窗格与 Agent 关联。",
        "last 24h" => "最近 24 小时",
        "Close {}?" => "关闭 {}?",
        "{} done item(s) · {} points counted as velocity" => "{} 个已完成项 · {} 点计入速率",
        "{} unfinished item(s) return to the backlog" => "{} 个未完成项返回 Backlog",
        "{} archived item(s) stay archived ({} points)" => "{} 个已归档项保持归档({} 点)",
        "Current work" => "当前工作",
        "All items" => "全部工作项",
        "Sprint {} ({})" => "冲刺 {}（{}）",
        "viewing: {}" => "正在查看：{}",
        "this sprint" => "本次冲刺",
        "velocity" => "速率",
        "active" => "活跃",
        "closed" => "已关闭",
        "planned" => "计划中",
        "cancelled" => "已取消",
        "Reason" => "原因",
        "Note" => "备注",
        "Board name:" => "看板名称:",
        "[ Create item ]" => "[ 新建工作项 ]",
        "[ Start ]" => "[ 启动 ]",
        "[ Link ]" => "[ 关联 ]",
        "[ Return for rework ]" => "[ 退回返工 ]",
        "Rework" => "返工",
        "To: {} (still running)" => "发给：{}（仍在运行）",
        "To: a new agent, with all earlier reasons" => "发给：新启动的 Agent，附历次退回原因",
        "(empty: type the reason, or press Enter to open $EDITOR)" => {
            "（空：直接输入原因，或按 Enter 打开 $EDITOR）"
        }
        "Tab field · Enter edit in $EDITOR/send · ↑/↓ scroll · Esc cancel" => {
            "Tab 切换 · Enter 在 $EDITOR 中编辑/发送 · ↑/↓ 滚动 · Esc 取消"
        }
        "[ Start sprint ]" => "[ 开始冲刺 ]",
        "[ Schedule sprint ]" => "[ 计划冲刺 ]",
        "[ Save sprint ]" => "[ 保存冲刺 ]",
        "[y/Enter] create sprint & items    [n/Esc] back to conversation" => {
            "[y/Enter] 创建冲刺与工作项    [n/Esc] 返回对话"
        }
        "[y] accept   [n] cancel" => "[y] 接受   [n] 取消",
        "[Enter] submit   [Esc] cancel" => "[Enter] 提交   [Esc] 取消",
        "[Enter] send   [Esc] cancel" => "[Enter] 发送   [Esc] 取消",
        "[Enter] save   [Esc] cancel" => "[Enter] 保存   [Esc] 取消",
        "[y] close sprint   [n] cancel" => "[y] 关闭冲刺   [n] 取消",
        "[y] unlink   [n] cancel" => "[y] 解除关联   [n] 取消",
        "Tab/Shift-Tab field · Enter open/select/edit · Esc cancel" => {
            "Tab/Shift-Tab 切字段 · Enter 打开/选择/编辑 · Esc 取消"
        }
        "Tab field · Enter open/select/run · Esc cancel" => {
            "Tab 切字段 · Enter 打开/选择/运行 · Esc 取消"
        }
        "Tab cycles fields · Enter next/link · Esc cancel" => {
            "Tab 循环字段 · Enter 下一个/关联 · Esc 取消"
        }
        "Tab field · Space/←/→ toggle mode · Enter next/submit · Esc cancel" => {
            "Tab 切字段 · Space/←/→ 切换模式 · Enter 下一个/提交 · Esc 取消"
        }
        "Tab field · Enter next/save · Esc cancel" => "Tab 切字段 · Enter 下一个/保存 · Esc 取消",
        "↑/↓ scroll · r refresh · w write markdown · Esc close" => {
            "↑/↓ 滚动 · r 刷新 · w 写入 Markdown · Esc 关闭"
        }
        "Enter send · Ctrl+G generate sprint · Ctrl+L clear · Esc close · ↑/↓ scroll" => {
            "Enter 发送 · Ctrl+G 生成冲刺 · Ctrl+L 清空 · Esc 关闭 · ↑/↓ 滚动"
        }
        "? / Esc close" => "? / Esc 关闭",
        "Esc / Enter close" => "Esc / Enter 关闭",
        // Status messages
        "no item selected" => "未选择工作项",
        "focused agent {} of {}" => "已跳到 Agent {}（{}）",
        "{}: its agent is not running; focused its tab" => "{} 的 Agent 不在运行；已跳到它的标签页",
        "{}: its agent is not running; focused its workspace" => {
            "{} 的 Agent 不在运行；已跳到它的工作区"
        }
        "{}: its agent is not running; reopened its worktree" => {
            "{} 的 Agent 不在运行；已重新打开它的 worktree"
        }
        "{} has not been started yet" => "{} 还没有启动",
        "{} is merged into {}; its worktree is gone" => "{} 已合并到 {}，worktree 已删除",
        "{} has no agent, workspace or worktree" => "{} 没有 Agent、工作区或 worktree",
        "{}: its agent, tab and workspace are closed" => {
            "{} 的 Agent 已退出，标签页和工作区也已关闭"
        }
        "{} marked" => "已标记 {} 项",
        "selection cleared" => "已清除选择",
        "nothing to undo" => "没有可撤销的操作",
        "diff opened in a pane" => "已在窗格中打开改动",
        "no items marked" => "没有已标记的工作项",
        "mark items with Space before archiving" => "归档前请先用 Space 标记工作项",
        "move cancelled" => "已取消移动",
        "rework: check the reason, then send it" => "返工：请核对原因，然后发送",
        "rework: a reason is required" => "返工：必须填写原因",
        "rework cancelled" => "已取消返工",
        "returning {} for rework…" => "正在把 {} 退回返工…",
        "{} is back In Progress; sent the reason to {}" => "{} 已回到进行中；原因已发给 {}",
        "{} is back In Progress; started {} with the reason" => {
            "{} 已回到进行中；已启动 {} 并附上原因"
        }
        "batch move cancelled" => "已取消批量移动",
        "no active sprint" => "无活跃冲刺",
        "no active sprint · V selects a planned one" => "无活跃冲刺 · 按 V 选择计划中的冲刺",
        "no active or closed sprint" => "没有活跃或已关闭的冲刺",
        "burndown closed" => "已关闭燃尽图",
        "cfd closed" => "已关闭累积流图",
        "swimlane closed" => "已关闭泳道图",
        "sprint history closed" => "已关闭冲刺历史",
        "cancelled column shown" => "已显示已取消列",
        "cancelled column hidden" => "已隐藏已取消列",
        "archived column shown" => "已显示已归档列",
        "archived column hidden" => "已隐藏已归档列",
        "historical sprint is read-only · V → All items to edit" => {
            "历史冲刺为只读 · 按 V 选择“全部工作项”再编辑"
        }
        "some marked items are not visible; reload with r" => "部分标记项不可见;按 r 刷新",
        "the marked items have no legal move in common" => "已标记项没有共同的合法流转",
        // Refused operations
        "{} is blocked by {}; finish or cancel those first" => {
            "{} 依赖的 {} 还没有完成；请先完成或取消它们"
        }
        "{} is not ready: {}; fix that first ({} edits the item)" => {
            "{} 未就绪：{}；请先解决这些问题（按 {} 编辑工作项）"
        }
        "{} does not meet the Definition of Done ({} returns it for Rework): {}" => {
            "{} 不满足完成定义（按 {} 退回返工）：{}"
        }
        "the DoD checks of {} are running in tab {}; \
         wait for them or stop them there, then accept it again" => {
            "{} 的完成定义校验正在标签页 {} 中运行；请等它们结束，或到那里停止它们，再重新接受"
        }
        "the DoD checks of {} are running; accept it once they are done" => {
            "{} 的完成定义校验正在运行；请等它们结束后再接受"
        }
        "bulk Done is disabled while [finalize] is enabled; \
         accept the items one at a time ({})" => {
            "启用 [finalize] 时不能批量移到完成；请逐个接受（按 {}）"
        }
        "batch Done is disabled while Definition of Done checks are enabled; \
         accept Review items one at a time (or use the CLI)" => {
            "启用完成定义校验时不能批量移到完成；请逐个接受（或使用 CLI）"
        }
        "no acceptance criteria" => "没有验收标准",
        "no description" => "没有描述",
        "not estimated" => "没有估点",
        "{} points is above {}; split it" => "{} 点超过上限 {}，请拆分",
        "{} open dependency" | "{} open dependencies" => "{} 个依赖未完成",
        "{} (reviewer: {})" => "{}（审核者：{}）",
        "{} (reviewer marked it unmet)" => "{}（审核者认为未满足）",
        "{} (`{}` exit {}){}" => "{}（`{}` 退出码 {}）{}",
        "{} (`{}` did not finish){}" => "{}（`{}` 没有运行完）{}",
        // Misc
        "yes" => "是",
        "no" => "否",
        "empty" => "空",
        "◀ start now ▶" => "◀ 立即开始 ▶",
        "◀ plan only ▶" => "◀ 仅计划 ▶",
        _ => text,
    }
}
