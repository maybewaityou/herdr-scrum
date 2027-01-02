//! TUI translations, chosen once before the first draw.

use crate::domain::{
    AGENT_CHECKING, AGENT_QUEUED, Assignment, EditedField, EventKind, ItemEvent, ItemFinalize,
    Message, Rework, ReworkBy, ReworkKind, Shortage, Status, Value, Wording, ordinal,
};
use crate::tui::app::{BoardColumn, Keymap, Lasted};
use crate::tui::ui::details::format_timestamp;
use crate::tui::ui::written::translate_written;

/// Localized label for a status, for use in TUI messages.
pub fn status_label(status: Status) -> &'static str {
    tr(status.label())
}

/// Names for the title of a column that has too little room for the beginning of its status, or
/// whose status begins like that of another column. The longest comes first, and the last one takes
/// two cells at most. No two columns have the same.
pub(super) fn short_column_names(column: BoardColumn) -> &'static [&'static str] {
    let BoardColumn::Status(status) = column else {
        return match locale() {
            Locale::En => &["Arc", "Ar"],
            Locale::Zh => &["归档", "归"],
        };
    };
    match (locale(), status) {
        (Locale::En, Status::Backlog) => &["Bac", "Ba"],
        (Locale::En, Status::Ready) => &["Rdy", "Rd"],
        (Locale::En, Status::InProgress) => &["In"],
        (Locale::En, Status::Blocked) => &["Blo", "Bl"],
        (Locale::En, Status::Review) => &["Rev", "Rv"],
        (Locale::En, Status::Done) => &["Do"],
        (Locale::En, Status::Cancelled) => &["Can", "Ca"],
        (Locale::Zh, Status::Backlog) => &["待"],
        (Locale::Zh, Status::Ready) => &["就"],
        (Locale::Zh, Status::InProgress) => &["进"],
        (Locale::Zh, Status::Blocked) => &["阻"],
        (Locale::Zh, Status::Review) => &["评"],
        (Locale::Zh, Status::Done) => &["完"],
        (Locale::Zh, Status::Cancelled) => &["取消", "取"],
    }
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

/// The kind of a Rework, as the cards name it.
pub(super) fn rework_kind_label(kind: ReworkKind) -> &'static str {
    match (locale(), kind) {
        (Locale::En, ReworkKind::Review) => "review",
        (Locale::En, ReworkKind::Checks) => "checks",
        (Locale::En, ReworkKind::Merge) => "merge",
        (Locale::En, ReworkKind::Human) => "by you",
        (Locale::Zh, ReworkKind::Review) => "审核未通过",
        (Locale::Zh, ReworkKind::Checks) => "校验未通过",
        (Locale::Zh, ReworkKind::Merge) => "合并失败",
        (Locale::Zh, ReworkKind::Human) => "你退回的",
    }
}

/// Who returned an item, for the details: the Reviewer agent's kind, automatic checks,
/// the Finalizer, or you.
pub(super) fn rework_who(rework: &Rework) -> String {
    match rework.kind {
        Some(ReworkKind::Review) => match &rework.agent_kind {
            Some(kind) => fill("Reviewer Agent {}", &[kind]),
            None => tr("Reviewer Agent").to_string(),
        },
        Some(ReworkKind::Checks) => tr("automatic checks").to_string(),
        Some(ReworkKind::Merge) => tr("Finalizer").to_string(),
        Some(ReworkKind::Human) => tr("you").to_string(),
        None => match rework.by {
            ReworkBy::Human => tr("you").to_string(),
            ReworkBy::AutomaticReview => tr("Automatic Review").to_string(),
        },
    }
}

/// What the details say above a Rework's reason: its kind when the record has one, who
/// returned it, when, and which time. For an old record without a kind, only who, when
/// and which time are said. `at` is the formatted local time.
pub(super) fn rework_header(rework: &Rework, count: usize, at: &str) -> String {
    let times = match locale() {
        Locale::Zh => format!("第 {count} 次"),
        Locale::En => format!("{} time", ordinal(count)),
    };
    match rework.kind {
        Some(ReworkKind::Human) => {
            format!("{} · {at} · {times}", rework_kind_label(ReworkKind::Human))
        }
        Some(kind) => format!(
            "{} · {} · {at} · {times}",
            rework_kind_label(kind),
            rework_who(rework)
        ),
        None => format!(
            "{} · {at} · {times}",
            fill("{} returned it", &[rework_who(rework)])
        ),
    }
}

/// A message from the service, in the language of the TUI. Values that are
/// messages of their own are translated with it; the others stay as they are.
pub fn translate(message: &Message) -> String {
    translate_with(message, &|_| None)
}

/// [`translate`], with the Machines of a board shown through `machine`, which returns the
/// text of a Machine value if it is one that is shown otherwise than by its name. Machine
/// names that stand in a `[machines.NAME]` key stay as they are.
pub fn translate_with(message: &Message, machine: &dyn Fn(&str) -> Option<String>) -> String {
    let template = tr(message.template);
    let literals: Vec<&str> = template.split("{}").collect();
    let mut output = literals.first().copied().unwrap_or_default().to_string();
    let mut values = message.values.iter();
    let has_time = Shortage::says(message.template);
    for (index, part) in literals.iter().enumerate().skip(1) {
        let before = literals[index - 1];
        let is_config_key = before.ends_with("[machines.") || before.ends_with("machines.");
        match values.next() {
            Some(Value::Text(text)) if has_time => output.push_str(&format_timestamp(text)),
            Some(Value::Text(text)) if !is_config_key => match machine(text) {
                Some(shown) => output.push_str(&shown),
                None => output.push_str(text),
            },
            Some(Value::Text(text)) => output.push_str(text),
            Some(Value::Written(text)) => output.push_str(&translate_written(text, machine)),
            Some(Value::Lasted(lasted)) => {
                output.push_str(&lasted_label(Lasted::since_contact(*lasted)));
            }
            Some(Value::Message(message)) => output.push_str(&translate_with(message, machine)),
            Some(Value::Joined {
                separator,
                messages,
            }) => {
                let texts: Vec<String> = messages
                    .iter()
                    .map(|it| translate_with(it, machine))
                    .collect();
                output.push_str(&texts.join(separator));
            }
            None => output.push_str("{}"),
        }
        output.push_str(part);
    }
    output
}

/// For the reports that the service writes: the TUI shows them in its own language.
pub(super) const WORDING: Wording = Wording::new(translate);

/// The waiting sentence of `assignment`, with the keys that `keymap` binds. An action
/// without a key is named as the card names it.
pub(super) fn waiting_message(
    keymap: &Keymap,
    assignment: Assignment,
    agent: &str,
    repo: &str,
) -> Message {
    let (answer, again) = keymap.waiting_keys(assignment);
    assignment.waiting_message(agent, repo, &answer, &again)
}

/// Replace the keys in a waiting sentence of `message`, also when it is the value of
/// another message, as the history of Automatic Review has it.
pub(super) fn with_waiting_keys(message: &mut Message, keymap: &Keymap) {
    if let Some(assignment) = Assignment::ALL
        .into_iter()
        .find(|assignment| assignment.waiting() == message.template)
    {
        let (answer, again) = keymap.waiting_keys(assignment);
        if message.values.len() >= 4 {
            message.values[2] = Value::Text(answer);
            message.values[3] = Value::Text(again);
        }
    }
    for value in &mut message.values {
        match value {
            Value::Message(message) => with_waiting_keys(message, keymap),
            Value::Joined { messages, .. } => {
                for message in messages {
                    with_waiting_keys(message, keymap);
                }
            }
            Value::Text(_) | Value::Written(_) | Value::Lasted(_) => {}
        }
    }
}

/// `text` with a waiting sentence at its end written with the keys of `keymap`.
pub fn waiting_keys_in_text(text: &str, keymap: &Keymap) -> String {
    match crate::domain::Waiting::ending(text) {
        Some((before, waiting)) => {
            let message =
                waiting_message(keymap, waiting.assignment, &waiting.agent, &waiting.repo);
            format!("{before}{}", translate(&message))
        }
        None => text.to_string(),
    }
}

/// The state of an agent, as Herdr names it, or that it waits for the checks of its item or for
/// their turn.
pub(super) fn agent_status_label(status: &str) -> &str {
    if locale() == Locale::En {
        return status;
    }
    match status {
        "working" => "工作中",
        "blocked" => "等待确认",
        "done" => "已停下",
        "idle" => "空闲",
        "unknown" => "未知",
        AGENT_CHECKING => tr(AGENT_CHECKING),
        AGENT_QUEUED => "排队中",
        _ => status,
    }
}

/// How long something has lasted, such as `12m`. For cards, which are narrow: the
/// Chinese has no blank before the unit, as in `3点`.
pub(super) fn lasted_label(lasted: Lasted) -> String {
    let (count, english, chinese) = match lasted {
        Lasted::Seconds(seconds) => (seconds, "s", "秒"),
        Lasted::Minutes(minutes) => (minutes, "m", "分钟"),
        Lasted::Hours(hours) => (hours, "h", "小时"),
        Lasted::Days(days) => (days, "d", "天"),
    };
    match locale() {
        Locale::En => format!("{count}{english}"),
        Locale::Zh => format!("{count}{chinese}"),
    }
}

/// How long a Done item took, such as `45m`, `1h8m` or `2d3h`; under a minute is `<1m`.
/// With `short`, only the largest unit, as in `1h`, for a narrow card. The Chinese has no
/// blank before the unit, as in `3点`.
pub(super) fn cycle_label(minutes: i64, short: bool) -> String {
    let minutes = minutes.max(0);
    let zh = locale() == Locale::Zh;
    if minutes < 1 {
        return if zh { "<1分钟" } else { "<1m" }.to_string();
    }
    let (count, unit, rest) = if minutes < 60 {
        (minutes, if zh { "分钟" } else { "m" }, None)
    } else if minutes < 1440 {
        let rest = minutes % 60;
        let unit = if zh { "分钟" } else { "m" };
        (
            minutes / 60,
            if zh { "小时" } else { "h" },
            Some((rest, unit)),
        )
    } else {
        let rest = (minutes % 1440) / 60;
        let unit = if zh { "小时" } else { "h" };
        (
            minutes / 1440,
            if zh { "天" } else { "d" },
            Some((rest, unit)),
        )
    };
    let mut label = format!("{count}{unit}");
    if !short
        && let Some((rest, unit)) = rest
        && rest > 0
    {
        label.push_str(&format!("{rest}{unit}"));
    }
    label
}

/// A status in the history, where the English is that of the CLI.
pub(super) fn history_status(status: Status) -> &'static str {
    match locale() {
        Locale::En => status.as_str(),
        Locale::Zh => status_label(status),
    }
}

/// What happened, in at most 14 columns: the history aligns what follows. The English
/// is that of the CLI, which is also what a newer version may have written.
pub(super) fn event_label(event: &ItemEvent) -> &str {
    let kind = event.event_kind().filter(|_| locale() == Locale::Zh);
    let Some(kind) = kind else {
        return &event.kind;
    };
    match kind {
        EventKind::Created => "创建",
        EventKind::Edited => "编辑",
        EventKind::Moved => "移动",
        EventKind::MoveUndone => "撤销移动",
        EventKind::Planned => "调整冲刺",
        EventKind::AddedToSprint => "加入冲刺",
        EventKind::RemovedFromSprint => "移出冲刺",
        EventKind::SprintClosed => "冲刺关闭",
        EventKind::SprintCancelled => "冲刺取消",
        EventKind::Started => "启动",
        EventKind::PreparationFailed => "准备失败",
        EventKind::StartFailed => "启动失败",
        EventKind::StartQueued => "排队等待启动",
        EventKind::StartUnqueued => "取消排队",
        EventKind::QueuedStartFailed => "排队启动失败",
        EventKind::Dispatched => "派发",
        EventKind::DispatchFailed => "派发失败",
        EventKind::OwnWorkKept => "另存已有内容",
        EventKind::Linked => "关联",
        EventKind::Unlinked => "解除关联",
        EventKind::Ranked => "排序",
        EventKind::Archived => "归档",
        EventKind::Unarchived => "恢复",
        EventKind::MovedToBoard => "转移看板",
        EventKind::ParentChanged => "修改父项",
        EventKind::DependencyAdded => "添加依赖",
        EventKind::DependencyRemoved => "移除依赖",
        EventKind::MachineChanged => "分配机器",
        EventKind::TakenBack => "收回",
        EventKind::ProgressSaved => "存下进度",
        EventKind::HandedOver => "转交",
        EventKind::Blocked => "阻塞",
        EventKind::Unblocked => "解除阻塞",
        EventKind::AgentSync => "同步 Agent",
        EventKind::AgentWaiting => "Agent 等待确认",
        EventKind::AgentWaitOver => "Agent 等待结束",
        EventKind::AgentOutput => "Agent 输出",
        EventKind::CompletionReported => "报告完工",
        EventKind::Prompted => "发送消息",
        EventKind::PromptNotDelivered => "消息未送到",
        EventKind::ReviewRequested => "请求审核",
        EventKind::ReviewApproved => "审核通过",
        EventKind::ReviewRejected => "审核驳回",
        EventKind::ReviewCancelled => "审核取消",
        EventKind::ReviewAborted => "审核中止",
        EventKind::AutoAccepted => "自动接受",
        EventKind::AutoDoneFailed => "自动接受失败",
        EventKind::ReworkRequested => "退回返工",
        EventKind::AutoReworkRequested => "自动退回返工",
        EventKind::FinalizeQueued => "排队等待合并",
        EventKind::PreparingAhead => "开始提前准备",
        EventKind::PreparedAhead => "提前准备好",
        EventKind::PrepareAheadFailed => "提前准备失败",
        EventKind::PreparedAheadVoid => "提前准备作废",
        EventKind::FinalizeRequested => "开始收尾",
        EventKind::FinalizeStopped => "收尾停下",
        EventKind::FinalizeCancelled => "收尾取消",
        EventKind::FinalizeAborted => "收尾中止",
        EventKind::FinalizeFailed => "收尾失败",
        EventKind::Finalized => "收尾完成",
        EventKind::ExtraChanges => "合并额外改动",
        EventKind::Pushed => "推送",
        EventKind::DodChecked => "完成定义校验",
        EventKind::DodCheckInterrupted => "校验被中断",
        EventKind::AutoReviewStopped => "自动审核停下",
        EventKind::TabLeftOpen => "标签页未关",
        EventKind::LeftoversEnded => "结束留下的程序",
        EventKind::LeftoversKept => "程序仍在运行",
        EventKind::ReportNotUsed => "完工报告未采用",
        EventKind::DodBypassed => "跳过完成定义",
        EventKind::DorBypassed => "跳过就绪定义",
        EventKind::Refined => "细化",
        EventKind::Escalated => "升级提醒",
        EventKind::ChangeFailed => "请求未完成",
    }
}

/// A field of an item in the note of an edit. The English is that of the CLI.
pub fn edited_field_label(field: EditedField) -> &'static str {
    if locale() == Locale::En {
        return field.as_str();
    }
    match field {
        EditedField::Title => "标题",
        EditedField::Kind => "类型",
        EditedField::Priority => "优先级",
        EditedField::Points => "点数",
        EditedField::Difficulty => "难度",
        EditedField::Labels => "标签",
        EditedField::ExternalRef => "外部引用",
        EditedField::DueOn => "截止日",
        EditedField::EstimateMinutes => "估时",
        EditedField::SpentMinutes => "实际用时",
        EditedField::Machine => "机器",
        EditedField::BaseBranch => "基础分支",
        EditedField::Description => "描述",
        EditedField::Acceptance => "验收标准",
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum Locale {
    En,
    Zh,
}

static LOCALE: std::sync::OnceLock<Locale> = std::sync::OnceLock::new();

/// Select the TUI language once, before the first draw: `name` is what `UiConfig::locale` gives.
pub fn set_locale(name: &str) {
    let locale = match name {
        "zh" => Locale::Zh,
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
        // The service has the text, so the table cannot spell it out.
        ItemFinalize::STOPPED => {
            "{} 没有给出结果就停下了；请到它的标签页里答复，或者重新接受、退回工作项"
        }
        _ => chinese(text).unwrap_or(text),
    }
}

/// Whether `text` has a translation. [`status_text!`] asks while compiling, where a
/// `match` on strings is not possible.
///
/// [`status_text!`]: super::status_text!
pub const fn is_translated(text: &str) -> bool {
    let mut entry = 0;
    while entry < TRANSLATIONS.len() {
        if is_same(TRANSLATIONS[entry].0, text) {
            return true;
        }
        entry += 1;
    }
    false
}

const fn is_same(one: &str, other: &str) -> bool {
    let (one, other) = (one.as_bytes(), other.as_bytes());
    if one.len() != other.len() {
        return false;
    }
    let mut at = 0;
    while at < one.len() {
        if one[at] != other[at] {
            return false;
        }
        at += 1;
    }
    true
}

/// Makes the lookup at run time and the constant for [`is_translated`] from one table.
macro_rules! translations {
    (match text { $($($english:literal)|+ => $chinese:tt $(,)?)+ }) => {
        fn chinese(text: &str) -> Option<&'static str> {
            let chinese = match text {
                $($($english)|+ => $chinese,)+
                _ => return None,
            };
            Some(chinese)
        }

        /// Each English text with its Chinese.
        pub(super) const TRANSLATIONS: &[(&str, &str)] = &[$($(($english, $chinese)),+),+];
    };
}

translations! {
    match text {
        // `config list`, which is in the language of the board
        "Values: {}" => "可以是：{}",
        "Default: {}" => "默认：{}",
        "  Now: {}" => "  现在：{}",
        "default" => "默认",
        "written there: {}" => "那里写的是 {}",
        "The settings as they are for all boards." => "对所有看板有效的设置。",
        "The settings as they are for the board {}." => "看板 {} 的设置。",
        "There is no such file, so every setting has its default." => "没有这个文件，所有设置都是默认值。",
        "There is a mistake in line {}, so only the defaults are known: {}" => "第 {} 行有错误，只能列出默认值：{}",
        "This file cannot be read, so only the defaults are known: {}" => "读不了这个文件，只能列出默认值：{}",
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
        "Your turn" => "轮到你",
        "Boards" => "看板",
        "Switch" => "切换",
        "Other boards" => "其他看板",
        "New item from it" => "转为工作项",
        "Dismiss" => "不处理",
        "Show all" => "显示全部",
        "Open only" => "只看未处理",
        "Details" => "详情",
        "Full details" => "完整详情",
        "Enter opens details (window too low)" => "按 Enter 打开完整详情（窗口太矮）",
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
        "Restore columns" => "恢复全部列",
        "Back to current work" => "回到当前工作",
        "Expand" => "展开",
        "To sprint" => "加入冲刺",
        "To backlog" => "移回 Backlog",
        "Dependencies" => "依赖",
        "Clear" => "清除标记",
        "Clear marks" => "清除标记",
        "Clear filter" => "清除过滤",
        "Clear marks, filter" => "先清除标记，再清除过滤",
        "Clear marks, columns" => "先清除标记，再恢复全部列",
        "Clear filter, columns" => "先清除过滤，再恢复全部列",
        "Clear marks, filter, columns" => "先清除标记，再清除过滤，再恢复全部列",
        "End input" => "结束输入",
        "More" => "更多",
        // Footer while an overlay is open
        "Scroll" => "滚动",
        "Choose" => "选择",
        "Select" => "确定",
        "Close" => "关闭",
        "Cancel" => "取消",
        "No" => "否",
        "Discard" => "放弃",
        "Discard notes" => "放弃笔记",
        "Press again to discard what you entered" => "再按一次放弃已输入的内容",
        "Back" => "返回",
        "Later" => "以后再说",
        "Refresh" => "刷新",
        "Send" => "发送",
        "Save" => "保存",
        "Add" => "添加",
        "Add / remove" => "添加/移除",
        "View" => "查看",
        "Change" => "切换",
        "Write" => "写入",
        "Draft" => "起草",
        "Actions" => "选行动项",
        "Create sprint" => "创建冲刺",
        "Generate plan" => "生成计划",
        "Clear chat" => "清空对话",
        "Change grouping" => "换分组",
        "Change mode" => "切换模式",
        "Change goal outcome" => "切换目标达成",
        "Add feedback" => "添加反馈",
        "Write docs/review" => "写入 docs/review",
        "Write Markdown" => "写入 Markdown",
        "Overwrite" => "覆盖",
        "Keep, counts as held" => "保留，记为已召开",
        "Skip to Retrospective" => "跳过，直接整理回顾",
        "Next field" => "下一字段",
        "Previous field" => "上一字段",
        "Open list" => "打开列表",
        "Edit text" => "编辑文字",
        "Open in editor" => "在编辑器中打开",
        "Create item" => "新建工作项",
        "Return for rework" => "退回返工",
        "Cancel the review" => "取消审核",
        "Cancel the merge" => "取消合并",
        "Leave the queue" => "取消排队",
        "Cancel the start" => "取消启动",
        "Put in the queue" => "加入队列",
        // Help titles
        "Items" => "工作项",
        "Sprints & reports" => "冲刺与报告",
        "General" => "通用",
        "Planner" => "规划器",
        "Planner preview" => "规划预览",
        // Help descriptions
        "previous / next column" => "上一列 / 下一列",
        "next / previous item" => "下一项 / 上一项",
        "next item that is your turn" => "下一个轮到你的工作项",
        "all boards: what waits there, and switch" => "所有看板：哪些在等你，并可切换",
        "open / close full details" => "打开 / 关闭完整详情",
        "show / hide details" => "显示 / 隐藏详情",
        "scroll details (when shown)" => "滚动详情(显示时)",
        "details top / bottom (when shown)" => "详情顶部 / 底部(显示时)",
        "filter items / clear the filter" => "过滤工作项/清除过滤",
        "new item / edit it in $EDITOR / only its title" => {
            "新建工作项 / 在 $EDITOR 中编辑 / 只改标题"
        }
        "prompt the agent / jump to it, its tab or its worktree" => {
            "给 Agent 发送消息 / 跳到它、它的标签页或 worktree"
        }
        "show the changes in a pane / request an agent review" => {
            "在窗格中查看改动 / 请求 Agent 审核"
        }
        "move item (or marked items)" => "移动工作项(或已标记项)",
        "mark / unmark for batch actions" => "标记/取消标记以批量操作",
        "archive / restore marked items" => "归档/恢复已标记项",
        "start Ready item (or marked items) or queue it" => {
            "启动就绪项(或已标记项),还不能启动的先排队"
        }
        "mark Done (human confirm)" => "标记完成(需人工确认)",
        "mark Done (you confirm; may merge) / push what is merged" => {
            "标记为已完成（由你确认，可能会合并）/ 推送已合并的内容"
        }
        "block (reason) / unblock (note)" => "阻塞(原因)/解除阻塞(备注)",
        "link workspace/tab/pane/agent / unlink" => "关联工作区/标签页/窗格/Agent / 解除关联",
        "choose what the item depends on" => "选择工作项的依赖",
        "into sprint / back to backlog (or marked items)" => {
            "加入冲刺/移回 Backlog(或已标记项)"
        }
        "Dependencies of {}" => "{} 的依赖",
        "assign item(s) to a machine; Ctrl-E: alias, colour" => {
            "把工作项分配给机器；Ctrl-E：别名和颜色"
        }
        // Assigning to a machine
        "Assign {} to a machine" => "把 {} 分配给机器",
        "Assign {} marked item(s) to a machine" => "把已标记的 {} 项分配给机器",
        "Assign" => "分配",
        "name: {}_" => "名称：{}_",
        "a name has 1 to 32 lowercase letters, digits or hyphens" => {
            "名称由 1 到 32 个小写字母、数字或连字符组成"
        }
        "(now)" => "（当前）",
        "no new items" => "不分配",
        "up to {}" => "难度上限：{}",
        "new:" => "新机器：",
        "cancel the assignment" => "取消分配",
        "only machines that are registered with the hub; \
         `herdr-scrum hub invite NAME` adds one" => {
            "只能选择在同步服务上登记过的机器；`herdr-scrum hub invite 名称` 可以添加"
        }
        "no contact with the hub for {}; `herdr-scrum hub status` says why" => {
            "已经 {} 没有连上同步服务；`herdr-scrum hub status` 会说明原因"
        }
        // Where a machine is
        "this computer" => "这台电脑",
        "online" => "在线",
        "online, up to 1m late" => "在线，最多晚一分钟",
        "offline {}" => "离线 {}",
        "{} offline {}: {}" => "{} 离线 {}：{}",
        "not connected yet" => "还没有连接过",
        "unknown" => "未知",
        "not registered" => "没有登记",
        "no item matches the filter" => "没有匹配过滤条件的工作项",
        "Confirm archive" => "确认归档",
        "Confirm archiving the marked items?" => "确认归档已标记项?",
        "{} already in the flow: {}" => "{} 个已进入流程:{}",
        "Archiving removes them from sprint stats (remaining, WIP, carryover)." => {
            "归档会使它们退出冲刺统计(剩余点数、WIP、结转)。"
        }
        "Cancel and set a final status (Done / Cancelled) instead." => {
            "请取消并先设置终态(完成 / 已取消)。"
        }
        "Confirm return to the backlog" => "确认移回 Backlog",
        "Take {} item(s) out of {}?" => "把 {} 个工作项移出 {}？",
        "They keep their status and agent, but no longer count for the sprint." => {
            "它们的状态和 Agent 不变，但不再计入这个冲刺。"
        }
        "return to the backlog cancelled · marks kept" => "已取消移回 Backlog · 标记保留",
        "archive cancelled · marks kept" => "已取消归档 · 标记保留",
        "view current work, all items or one sprint" => "查看当前工作、全部工作项或某个冲刺",
        "once it is under way or queued: see or cancel it" => "进行中或排队时：查看或取消它",
        "starting" => "启动中",
        "copying ignored files ({})" => "正在复制被忽略的文件（{}）",
        "running setup" => "正在运行 setup",
        "reviewing" => "审核中",
        "returning" => "退回中",
        "messaging" => "发送消息中",
        "return Review item for rework, with the reason" => "附上原因，把评审中的工作项退回返工",
        "agent approved" => "Agent 已通过",
        "Definition of Done" => "完成定义",
        "Sprint Goal" => "冲刺目标",
        "{}/{} items" => "{}/{} 项",
        "{}d left" => "剩 {} 天",
        "overdue {}d" => "已超期 {} 天",
        "X to close" => "按 X 关闭",
        "{} to close" => "按 {} 关闭",
        "your turn: {} ({})" => "轮到你：{}（{}）",
        "other boards: {} ({})" => "其他看板：{}（{}）",
        "other boards: {}" => "其他看板：{}",
        "others: {} ({})" => "其他：{}（{}）",
        "others: {}" => "其他：{}",
        "+{} ({})" => "+{}（{}）",
        "a result waits" => "有结果待查看",
        "shared" => "已共享",
        "copy failed" => "副本没有送到",
        "shared, copy failed" => "已共享，副本没有送到",
        // The board of another machine
        "main machine {}" => "主机 {}",
        "main machine {} offline {}" => "主机 {} 离线 {}",
        "{} offline {}" => "{} 离线 {}",
        "as of {}" => "内容截至 {}",
        "no copy yet" => "还没有副本",
        "{}s ago" => "{} 秒前",
        "{} ago" => "{}前",
        "offline" => "离线",
        "hub out of reach" => "连不上同步服务",
        "hub out of reach for {}" => "连不上同步服务 {}",
        "hub down" => "同步断开",
        "not updated" => "内容不会更新",
        "on {}, as of {}" => "在主机 {} 上，内容截至 {}",
        "on {}, no copy yet" => "在主机 {} 上，还没有副本",
        " No copy yet " => " 还没有副本 ",
        "The board appears here once {} has sent its first copy" => {
            "主机 {} 送来第一份副本之后，看板就会出现在这里"
        }
        "this board is read-only here; change it on its main machine {}" => {
            "这里只能查看，请在主机 {} 上修改"
        }
        "editable" => "可以修改",
        "this board is read-only here; change it on its main machine {}, or update herdr-scrum there to do it from here" => {
            "这里只能查看，请在主机 {} 上修改；更新那里的 herdr-scrum 之后，也可以在这里修改"
        }
        "this can only be done on the main machine {}" => "这只能在主机 {} 上做",
        "only one item at a time can be changed from here; change several on the main machine {}" => {
            "从这里一次只能修改一项；要修改多项，请到主机 {} 上做"
        }
        "a move on the board of another machine cannot be undone; move the item back instead" => {
            "在另一台机器的看板上，移动不能撤销；请把工作项移回去"
        }
        "{} checks and merges it as its settings say." => "由主机 {} 按它的设置校验并合并。",
        "change: {}" => "修改：{}",
        // What the Main Machine is asked for.
        "accept {}" => "接受 {}",
        "return {}" => "退回 {}",
        "move {} to {}" => "把 {} 移到“{}”",
        "block {}" => "阻塞 {}",
        "unblock {}" => "解除 {} 的阻塞",
        "put {} into {}" => "把 {} 加入 {}",
        "take {} out of {}" => "把 {} 移出 {}",
        "reorder {}" => "调整 {} 的顺序",
        "archive {}" => "归档 {}",
        "restore {}" => "恢复 {}",
        "edit {}" => "编辑 {}",
        "create {}" => "新建{}",
        "let {} depend on {}" => "让 {} 依赖 {}",
        "let {} no longer depend on {}" => "让 {} 不再依赖 {}",
        "the new item" => "工作项",
        "{}: sent to {}…" => "{}：已发给 {}…",
        "sent to {}…" => "已发给 {}…",
        "changing" => "修改中",
        // What came of it.
        "{} accepted; it is being checked" => "已接受 {}，正在校验",
        "{} accepted; it is being merged" => "已接受 {}，正在合并",
        "{} returned for a Rework" => "已退回 {} 返工",
        "{} moved" => "已移动 {}",
        "created {}" => "已创建 {}",
        "{} was not changed again: {} has not answered yet" => "{} 没有再次修改：{} 还没有回答",
        "{} was not changed: {} has something else by now in {}" => {
            "{} 没有修改：主机 {} 上这些内容已经不同：{}"
        }
        "{} shows both" => "按 {} 对照两边的内容",
        "{} goes on with what you wrote" => "按 {} 从你写的内容继续",
        "restore it first ({})" => "请先恢复它（{}）",
        "restore it first ({}), then {} goes on with what you wrote" => {
            "请先恢复它（{}），然后再按 {} 从你写的内容继续"
        }
        "keep this form open, restore the item on the main machine {}, then send it again with {}" => {
            "请让表单开着，先在主机 {} 上恢复它，再用 {} 重新发送"
        }
        "closed; what you wrote is kept until {} has answered" => {
            "已关闭；在 {} 回答之前，你写的内容会一直留着"
        }
        "{} is as it was, so nothing was sent" => "{} 没有改动，所以没有发送",
        "{}: what you wrote is kept; {} goes on with it" => "{}：你写的内容已保留，按 {} 继续",
        "{} is as it was" => "{} 没有改动",
        "edit cancelled" => "已取消编辑",
        "edit: title is required" => "编辑：必须填写标题",
        "edit: points must be 0..=100" => "编辑：点数必须在 0 到 100 之间",
        "this is what you wrote about {} before; it is not saved yet" => {
            "这是你之前为 {} 写的内容，还没有保存"
        }
        "{} has changed on the board since you started: {}. Saving replaces that if you have changed the same field, and keeps it otherwise." => {
            "你开始编辑之后，看板上的 {} 有改动：{}。你也改过的内容，保存时会换成你写的；其他的保持不变。"
        }
        "{} was not saved: {}" => "{} 没有保存：{}",
        "{} was not saved, because others have changed the same since you began. On the board now: {}. Save again to replace that with what you wrote." => {
            "{} 没有保存，因为你开始编辑之后，别人也改了同样的内容。看板上现在是：{}。再保存一次，就会换成你写的内容。"
        }
        "what you wrote about {} cannot be read here; go on with it in your editor" => {
            "这里读不出你为 {} 写的内容，请在编辑器里继续"
        }
        "what you wrote about {} has a mistake; go on with it in your editor: {}" => {
            "你为 {} 写的内容有错误，请在编辑器里继续：{}"
        }
        "somebody else has written about {} meanwhile, and that is not saved either; discard this to go on with that" => {
            "这期间别处也为 {} 写了内容，同样没有保存；放弃这里的内容，就能从那边继续"
        }
        "{}: what you wrote is discarded" => "{}：已放弃你写的内容",
        "{} has changed on {} since this copy; edit it once the next one is here" => {
            "{} 在 {} 上改过，这份副本里还没有；等下一份副本到了再编辑"
        }
        "the next copy from {} shows what it has now; decide then" => {
            "{} 的下一份副本会带来它现在的内容，到时再决定"
        }
        "Discard what you wrote about {}?" => "放弃你为 {} 写的内容？",
        "{}: changed by others too" => "{}：别人也改了",
        "Nothing was saved. Since you began, this has changed on {} as well:" => {
            "没有保存。你开始编辑之后，主机 {} 上也改了这些内容："
        }
        "On {} now:" => "主机 {} 上现在是：",
        "Yours:" => "你写的是：",
        "(nothing)" => "（空）",
        "too long for the answer; the next copy shows it" => "内容太长，回答里放不下；下一份副本会带来",
        "  … {} lines are the same" => "  … {} 行相同",
        "Only you have changed: {}" => "只有你改了：{}",
        "Send mine" => "发送我的内容",
        "Go on editing" => "继续编辑",
        "Discard mine" => "放弃我的内容",
        "{}: this computer has no connection to {}" => {
            "{}：这台电脑和 {} 没有连接"
        }
        "{}: {} has been offline for {}" => "{}：{} 已离线 {}",
        "{}: the hub cannot be reached" => "{}：连不上同步服务",
        "{}: {} has no live connection and did not notice in time" => {
            "{}：{} 没有实时连接，没能及时看到"
        }
        "{}: {} did not react in time" => "{}：{} 没有及时处理",
        "no answer from {}: whether the new item was created shows in the next copy, and it is not sent again before that" => {
            "{} 没有回答：不知道有没有建成，下一份副本会显示；在那之前不会再次发送"
        }
        "no answer from {}: whether {} was changed shows in the next copy" => {
            "{} 没有回答：不知道 {} 有没有改成，请看下一份副本"
        }
        "{}: the hub does not ask {}: {}" => "{}：同步服务没有转给 {}：{}",
        "{}: herdr-scrum on {} is too old; update it there" => {
            "{}：{} 上的 herdr-scrum 太旧，请在那里更新"
        }
        "{}: herdr-scrum on {} is too old for that; update it there" => {
            "{}：{} 上的 herdr-scrum 太旧，做不了这件事；请在那里更新"
        }
        "{}: the settings of {} do not let this computer do that; set may_change = true there" => {
            "{}：{} 的设置不允许这台电脑修改；请在那里设置 may_change = true"
        }
        "{} was not changed" => "{} 没有修改",
        "the new item was not created" => "没有新建工作项",
        "{}: it is not on the board of {}; send it again if you still want it" => {
            "{}：{} 的看板上没有它；如果还需要，请再次发送"
        }
        "nothing was changed: {} is archived now" => "没有修改：{} 现在已归档",
        "nothing was changed: {} is {} now" => "没有修改：{} 现在处于“{}”状态",
        "nothing was changed: the active sprint is {} now" => "没有修改：现在进行中的冲刺是 {}",
        "nothing was changed: there is no active sprint any more" => {
            "没有修改：现在没有进行中的冲刺"
        }
        "nothing was changed: {} was reported again; look at the new report first" => {
            "没有修改：{} 又有了新的报告，请先看新的报告"
        }
        "nothing was changed: {} has no Completion Report any more" => {
            "没有修改：{} 已经没有完工报告"
        }
        "nothing was changed: {} came to Review again meanwhile" => {
            "没有修改：{} 这期间又一次进入了“评审”"
        }
        "nothing was changed: {}" => "没有修改：{}",
        // What the Main Machine says in English, see `written.rs`.
        "{} is blocked by {}" => "{} 依赖的 {} 还没有完成",
        "{} does not meet the Definition of Done: {}" => "{} 不满足完成定义：{}",
        "the DoD checks of {} are running" => "{} 的完成定义校验正在运行",
        "the DoD checks of {} are running in tab {}" => "{} 的完成定义校验正在标签页 {} 中运行",
        "the DoD checks of {} are waiting for their turn" => "{} 的完成定义校验还在排队",
        "{} is being reviewed by {}" => "{} 正由审核者 {} 审核",
        "{} is being merged by {}" => "{} 正由收尾 Agent {} 合并",
        "{} is already accepted and waits to be merged ({})" => {
            "{} 已被接受，正在排队等待合并（{}）"
        }
        "the agent of {} is in the Herdr session {}" => "{} 的 Agent 在 Herdr 会话 {} 里",
        "cannot move an item from {} to {}" => "工作项不能从“{}”移到“{}”",
        "item must be Blocked before unblocking (currently {})" => {
            "只有“阻塞”状态的工作项可以解除阻塞（现在是“{}”）"
        }
        "{} goes on by itself once its {} has an answer; `item focus {}` takes you there" => {
            "{} 有 Agent 在等回答（{}），得到回答之后会自己继续；`item focus {}` 可以跳到那里"
        }
        "cannot move a {} item between sprints and backlog" => "“{}”状态的工作项不能移入或移出冲刺",
        "cannot rank {} relative to {}: different status or priority" => {
            "{} 不能排到 {} 旁边：状态或优先级不同"
        }
        "rank anchor not found in the same list: {}" => "同一列表里已经没有 {}",
        "item {} is archived; unarchive it first" => "{} 已归档，请先恢复它",
        "item {} cannot depend on itself" => "{} 不能依赖它自己",
        "dependency would create a cycle: {} already depends on {}" => {
            "依赖会形成循环：{} 已经依赖 {}"
        }
        "{} is not blocked by {}" => "{} 没有依赖 {}",
        "changed on the board in the meantime: {}" => "看板上这期间改过：{}",
        "title must not be empty" => "标题不能为空",
        "priority must be between 1 and 5" => "优先级必须在 1 到 5 之间",
        "points must be between 0 and 100" => "点数必须在 0 到 100 之间",
        "the name of a machine must be 1 to 32 lowercase letters, digits or hyphens" => {
            "机器名只能用小写字母、数字和连字符，长度 1 到 32"
        }
        "{} has been away for {} and gets no new items" => "{} 已离开 {}，不会得到新的工作项",
        "{} is not the active sprint any more" => "{} 已经不是进行中的冲刺",
        "this board is not on {} any more" => "这块看板已经不在 {} 上",
        "{} cannot read its settings at the moment" => "{} 现在读不了它的设置",
        "this is too long to be sent to another machine: {} KB, and at most {} KB are possible; shorten it by {} KB" => {
            "内容太长，不能发给另一台机器：{} KB，最多 {} KB；请缩短 {} KB"
        }
        "it has left the board, or that is not shared any more" => {
            "它已经离开这块看板，或者看板不再共享"
        }
        "Automatic Review does not begin if the item was moved from another machine; start the review on the main machine" => {
            "从另一台机器移动的工作项不会开始自动审核；请在主机上开始审核"
        }
        "{} was {}; archiving removes it from sprint stats" => {
            "{} 原来处于“{}”状态；归档之后，冲刺统计里不再有它"
        }
        "the sprint of {} is closed, so it returned to the Backlog" => {
            "{} 所在的冲刺已关闭，所以它回到了 Backlog"
        }
        "the agents of this board and their changes are on its main machine {}" => {
            "这块看板的 Agent 和它们的改动都在主机 {} 上"
        }
        "this board will not be updated: {}" => "这块看板不会更新：{}",
        "the hub does not accept this computer any more; run `herdr-scrum hub connect` \
         with a new connection code" => {
            "同步服务不再接受这台电脑；请用新的连接码运行 `herdr-scrum hub connect`"
        }
        "the hub does not know this version of herdr-scrum; `herdr-scrum hub status` \
         says more" => {
            "同步服务不认识这里的插件版本；`herdr-scrum hub status` 有详细说明"
        }
        "the hub cannot be used any more; `herdr-scrum hub status` says what to do" => {
            "同步服务已经不能用了；`herdr-scrum hub status` 说明该怎么办"
        }
        "{} has herdr-scrum {} (database version {}), which is newer than {} here ({}); \
         update the plugin on this computer" => {
            "主机 {} 上的插件是 {}（数据库版本 {}），比这里的 {}（{}）新；请更新这台电脑上的插件"
        }
        "the hub does not show this board here any more; `herdr-scrum boards join` joins it \
         again if it is still shared, `herdr-scrum boards leave` ends it here" => {
            "同步服务不再让这台机器看这块看板；如果它还在共享，用 `herdr-scrum boards join` 重新加入，\
             否则用 `herdr-scrum boards leave` 退出"
        }
        "a new copy was not accepted: its signature is wrong, so it is not from {}" => {
            "没有采用新的副本：签名不对，它不是主机 {} 发来的"
        }
        "a new copy was not accepted: it is damaged" => "没有采用新的副本：它的内容已损坏",
        "a copy was not accepted: it is older than the one here" => {
            "没有采用收到的副本：它比这里的更旧"
        }
        "no new copy: {}" => "取不到新的副本：{}",
        "new copies only arrive once a minute; `herdr-scrum watch install` has them arrive \
         within seconds" => {
            "新的内容每分钟才到达一次；运行 `herdr-scrum watch install` 后几秒内就会到达"
        }
        "run `herdr-scrum watch install` to have this board updated: `hub run` does not run here" => {
            "运行 `herdr-scrum watch install` 才会更新：这台机器上没有运行 `hub run`"
        }
        "New version · press {} and reopen the board" => "有新版本 · 按 {} 退出后重新打开看板",
        "New version: {}, then reopen" => "有新版本：按 {} 后重新打开",
        "New: {}, then reopen" => "新版：按 {} 后重开",
        "New: {}, reopen" => "新版：{} 后重开",
        "scope" => "范围",
        "not ready" => "未就绪",
        "Sprint Review" => "冲刺评审",
        "feedback" => "反馈",
        "Retrospective" => "回顾",
        "Action items" => "行动项",
        "{} exists already. Overwrite it, or keep it?" => "{} 已存在。覆盖还是保留？",
        "no notes yet: have the planner draft them, or write them yourself" => {
            "还没有笔记：可以让规划器起草，也可以自己写"
        }
        "the actions marked [x] go into the Product Backlog when you write" => {
            "写入文档时，标记 [x] 的行动项会进入 Product Backlog"
        }
        "the planner is drafting… you can close this meanwhile" => {
            "规划器正在起草…期间可以关闭这个窗口"
        }
        "{} is closed. Hold its Sprint Review now?" => "{} 已关闭。现在整理冲刺评审吗？",
        "It covers the Increment, and feedback goes into the Product Backlog." => {
            "内容是本冲刺的增量；收到的反馈会进入 Product Backlog。"
        }
        "Go on with the Retrospective of {}?" => "接着整理 {} 的回顾吗？",
        "It covers what was returned or blocked, and the time in each stage." => {
            "内容包括退回、阻塞和各阶段耗时。"
        }
        "I and T open them at any time." => "随时可以按 I 打开评审，按 T 打开回顾。",
        "later: I opens the Sprint Review, T the Retrospective" => {
            "以后再说：按 I 打开冲刺评审，按 T 打开回顾"
        }
        "retrospective closed" => "已关闭回顾",
        "retrospective closed · T brings the notes back" => {
            "已关闭回顾 · 按 T 可恢复未写入的笔记"
        }
        "retrospective refreshed" => "已刷新回顾",
        "Discard these notes?" => "放弃这些笔记？",
        "your notes are discarded" => "已放弃你的笔记",
        "these are the notes in the document" => "这里是文档里的笔记",
        "Edit the notes. Mark an action with [x] to put it into the Product Backlog." => {
            "请修改笔记。把行动项标记为 [x]，它就会进入 Product Backlog。"
        }
        "notes updated, not written yet" => "笔记已更新，还没有写入文档",
        "your notes are here, e goes on from them: {}" => "你写的笔记在这里，按 e 从那里继续：{}",
        "draft added · edit it before you write the document" => {
            "已加入草稿 · 请先修改，再写入文档"
        }
        "the draft of the retrospective is ready · T to open it" => "回顾草稿已就绪 · 按 T 打开",
        "edit the draft first, then write it" => "请先修改草稿，再写入文档",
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
        "DoD" => "完成定义",
        "accepting runs the checks not yet passed on this commit" => {
            "接受时会运行在当前提交上尚未通过的校验"
        }
        "the checks are running; accept once they are done" => "校验正在运行；请等它们结束后再接受",
        "the checks are waiting for their turn; accept once they are done" => {
            "校验还在排队；请等它们结束后再接受"
        }
        "checking" => "校验中",
        "queued to be checked" => "排队校验",
        "checks passed" => "校验已通过",
        "checks failed" => "校验未通过",
        "checks interrupted" => "校验被中断",
        "the next sync starts them" => "由下一次同步启动",
        "Automatic Review" => "自动审核",
        "starting a Reviewer" => "正在启动审核者",
        "checking the quota" => "正在查额度",
        "returning for Rework" => "正在退回返工",
        "accepting" => "正在接受",
        "needs you" => "需要你处理",
        "the next sync does it" => "由下一次同步完成",
        "reported without a new commit since the Rework" => "返工后没有新提交就报告了完工",
        "no automatic Rework left; {}" => "自动返工次数已用完；{}",
        "{} ended without a verdict" => "{} 没有给出结论就结束了",
        "the DoD checks have no result: {}" => "完成定义的校验没有结果：{}",
        "its worktree could not be prepared: {}" => "无法准备它的 worktree：{}",
        "DoD checks failed: {}" => "完成定义的校验未通过：{}",
        "{} rejected it: {}" => "{} 驳回：{}",
        "{} rejected it" => "{} 已驳回",
        "cannot start a Reviewer: {}" => "无法启动审核者：{}",
        "the Developer Agent {} is Waiting for Approval in {}; \
         answer it ({} on the board), then start the item again ({})" => {
            "实现 Agent {} 正在 {} 等待你确认；请先回答它（看板上按 {}），再重新启动工作项（{}）"
        }
        "the Developer Agent {} is Waiting for Approval in {}; \
         answer it ({} on the board), then return the item again ({})" => {
            "实现 Agent {} 正在 {} 等待你确认；请先回答它（看板上按 {}），再重新退回工作项（{}）"
        }
        "the Reviewer {} is Waiting for Approval in {}; \
         answer it ({} on the board), then start the review again ({})" => {
            "审核者 {} 正在 {} 等待你确认；请先回答它（看板上按 {}），再重新开始审核（{}）"
        }
        "the Finalizer {} is Waiting for Approval in {}; \
         answer it ({} on the board), then accept the item again ({})" => {
            "收尾 Agent {} 正在 {} 等待你确认；请先回答它（看板上按 {}），再重新接受工作项（{}）"
        }
        "{} waits for you: {}" => "等你确认：{}（{}）",
        "{} waits for you" => "等你确认：{}",
        "{} goes on once its {} has an answer; {} takes you there" => {
            "{} 在等人回答它的{}；按 {} 跳过去，回答后会自动继续"
        }
        "the Developer Agent {} is Waiting for Approval" => "实现 Agent {} 正在等待你确认",
        "the Reviewer {} is Waiting for Approval" => "审核者 {} 正在等待你确认",
        "the Finalizer {} is Waiting for Approval" => "收尾 Agent {} 正在等待你确认",
        "the Developer Agent {} is not waiting any more" => "实现 Agent {} 不再等待",
        "the Reviewer {} is not waiting any more" => "审核者 {} 不再等待",
        "the Finalizer {} is not waiting any more" => "收尾 Agent {} 不再等待",
        "{} waits for you in {}: {}, then {}" => "{} 在 {} 等你确认：先按 {}，再按 {}",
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
            "Agent 报告了完工；请核对验收标准。"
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
        "queued to be merged" => "排队等待合并",
        "queued to be merged · next" => "排队等待合并 · 下一项",
        "queued to be merged · {} ahead" => "排队等待合并 · 前面 {} 项",
        "preparing ahead · {} is merged first" => "提前准备 · 先合并 {}",
        "prepared ahead · waits until {} is merged" => "已提前准备好 · 等 {} 合并",
        "could not be prepared ahead · counts once {} is merged" => {
            "提前准备失败 · {} 合并后才算数"
        }
        "starting a Finalizer" => "正在启动收尾 Agent",
        "starting its agent" => "正在启动 Agent",
        "queued to start · waits for {}" => "排队等待启动 · 等 {}",
        "the merge of {} ({}) into {}" => "{}（{}）合并进 {}",
        "after a squash or a cherry-pick, Git cannot tell that it is merged: \
         `herdr-scrum item start {}` starts the item anyway" => {
            "用 squash 或 cherry-pick 合并时，Git 看不出已经合并：运行 \
             `herdr-scrum item start {}` 就会启动这一项"
        }
        "queued to start · next once In Progress has room" => {
            "排队等待启动 · “进行中”有空位时是下一项"
        }
        "queued to start · waits for room, {} ahead" => "排队等待启动 · 等空位，前面 {} 项",
        "its agent was started" => "已启动 Agent",
        "its agent was not started" => "Agent 没有启动",
        "taken out of the start queue" => "已移出启动队列",
        "starting already" => "已经在启动",
        "already queued · waits for {}" => "已经在排队 · 等 {}",
        "already queued · next once In Progress has room" => {
            "已经在排队 · “进行中”有空位时是下一项"
        }
        "already queued · waits for room, {} ahead" => "已经在排队 · 等空位，前面 {} 项",
        "starts now" => "马上启动",
        "waits until In Progress has room, {} ahead" => "等“进行中”有空位，前面 {} 项",
        "finalized" => "已完成合并与清理",
        "finalize failed" => "收尾失败",
        "finalize cancelled" => "收尾已取消",
        "Finalizer" => "收尾 Agent",
        "Extra Changes" => "额外改动",
        "sprint review + feedback / retrospective + your notes" => {
            "冲刺评审与反馈 / 回顾与你的笔记"
        }
        "follow-ups: what agents left for later" => "遗留事项:Agent 留待以后处理的内容",
        "choose" => "选择",
        "dismiss it" => "标记为不处理",
        "next / previous action" => "下一个 / 上一个行动项",
        "requirements → sprint planner / daily standup" => "需求 → 冲刺规划器 / 每日站会",
        "reload board / edit the settings of this computer" => "刷新看板 / 修改这台电脑的配置",
        "undo the last single-item move" => "撤销上一次单项移动",
        "clear marks, filter, expanded column, then quit" => {
            "清除标记、过滤，再恢复全部列，最后退出"
        }
        "clear marks, filter, columns, closed sprint; then quit" => {
            "清除标记、过滤，再恢复全部列，离开已关闭冲刺，最后退出"
        }
        "quit at once" => "立即退出",
        "close; where you write it is a letter" => "关闭；输入文字时就是字母",
        "quit" => "退出",
        "scroll" => "滚动",
        "edit / refresh" => "编辑 / 刷新",
        "refresh" => "刷新",
        "write Markdown" => "写入 Markdown",
        "close" => "关闭",
        "top / bottom" => "顶部 / 底部",
        "next / previous field" => "下一字段 / 上一字段",
        "open / select / confirm" => "打开 / 选择 / 确认",
        "cancel; twice to discard what you entered" => "取消；按两次放弃已输入的内容",
        "type" => "输入文字",
        "delete character / clear" => "删除字符 / 清空",
        "end the input, keep the filter" => "结束输入，保留过滤",
        // More of the help
        "no key" => "未绑定",
        "`{}` (no key)" => "`{}`（未绑定）",
        "{} (set `{}` in `[keys]`)" => "{}（可以在 `[keys]` 里设置 `{}`）",
        "Mouse" => "鼠标",
        "Wheel" => "滚轮",
        "Click" => "单击",
        "Double-click" => "双击",
        "expand / open" => "展开 / 打开",
        "Marks on the cards" => "卡片上的标记",
        "marked" => "已标记",
        "waits for other items" => "等待其他工作项",
        "other agents" => "其他 Agent",
        "Overlays" => "浮层",
        "All of them" => "所有浮层",
        "Review, merge" => "审核、合并",
        "Input & questions" => "输入与提问",
        "Forms" => "表单",
        "Lists" => "列表",
        "Questions" => "提问",
        "show/hide Cancelled / Archived, expand a column for more" => {
            "显示或隐藏已取消列 / 已归档列 / 展开看更多"
        }
        "up / down within the priority group" => "在同一优先级组内上移 / 下移",
        "start or plan / edit / close a sprint" => "开始或计划 / 编辑 / 关闭冲刺",
        "burndown / cumulative flow / flow / swimlanes" => "燃尽图 / 累积流图 / 流动 / 泳道图",
        "show / hide this help" => "显示 / 隐藏帮助",
        "scroll or choose" => "滚动或选择",
        "top" => "顶部",
        "switch" => "切换",
        "view" => "查看",
        "change grouping" => "换分组",
        "add feedback" => "添加反馈",
        "write docs/review" => "写入 docs/review",
        "write" => "写入",
        "discard notes" => "放弃笔记",
        "draft" => "起草",
        "edit in $EDITOR" => "在 $EDITOR 中编辑",
        "select it" => "选中它",
        "new item from it" => "转为工作项",
        "show all / open only" => "显示全部 / 只看未处理",
        "cancel it" => "取消它",
        "jump to the agent" => "跳到 Agent",
        "a key, title, agent, machine, label, description or ref" => {
            "按编号、标题、Agent、机器、标签、描述或外部引用过滤"
        }
        "a key or title" => "按编号或标题过滤",
        "clear" => "清空",
        "change" => "切换",
        "select" => "确定",
        "cancel" => "取消",
        "add / remove, saved at once" => "添加 / 移除，立即保存",
        "change goal outcome" => "切换目标达成",
        "keep the document" => "保留文档",
        "skip to Retrospective" => "跳过，直接整理回顾",
        "send" => "发送",
        "generate plan" => "生成计划",
        "clear chat" => "清空对话",
        "close; twice to discard an unsent message" => "关闭；按两次放弃未发送的消息",
        "create sprint" => "创建冲刺",
        // Form labels
        "Title" => "标题",
        "Kind" => "类型",
        "Priority" => "优先级",
        "Sprint" => "冲刺",
        "Points" => "点数",
        "Difficulty" => "难度",
        "Labels" => "标签",
        "Description" => "描述",
        "Acceptance" => "验收标准",
        "Acceptance criteria" => "验收标准",
        "Dry run" => "试运行",
        "Workspace" => "工作区",
        "Tab" => "标签页",
        "Pane" => "窗格",
        "Days" => "天数",
        "Goal" => "目标",
        "Mode" => "模式",
        "Name" => "名称",
        "FIELD" => "字段",
        "VALUE" => "值",
        "auto" => "自动",
        "current" => "当前冲刺",
        "  ({} lines)" => "  （{} 行）",
        "Start {}" => "启动 {}",
        "Review {}" => "审核 {}",
        // Difficulties
        "easy" => "简单",
        "medium" => "中等",
        "hard" => "困难",
        "medium by default" => "中等（没有标明）",
        "not set" => "未标明",
        "no difficulty" => "不标难度",
        // Kinds
        "feature" => "功能",
        "task" => "任务",
        "fix" => "修复",
        "infra" => "基建",
        "spike" => "调研",
        "improve" => "改进",
        // Cards and the header
        "{}pt" => "{}点",
        "{}/{}pt" => "{}/{}点",
        "{}… {}s" => "{}… {} 秒",
        "filter: {}" => "过滤：{}",
        "filter: {}_" => "过滤：{}_",
        "due {}" => "截止 {}",
        "due {} · overdue" => "截止 {} · 已超期",
        "due {} overdue" => "截止 {} 已超期",
        "merge queue · next" => "排队合并 · 下一项",
        "merge · next" => "合并 · 下一项",
        "merge next" => "合并下一项",
        "merge" => "合并",
        "merge queue · {} ahead" => "排队合并 · 前面 {} 项",
        "merge · {} ahead" => "合并 · 前面 {} 项",
        "merge +{}" => "合并 +{}",
        "preparing ahead · after {}" => "提前准备 · 前一项 {}",
        "preparing ahead · {}" => "提前准备 · {}",
        "preparing ahead" => "提前准备",
        "prepared ahead · waits for {}" => "已提前准备好 · 等 {}",
        "prepared · after {}" => "已准备好 · 等 {}",
        "prepared" => "已准备好",
        "prepare failed · after {}" => "提前准备失败 · 前一项 {}",
        "prepare failed · {}" => "提前准备失败 · {}",
        "prepare failed" => "提前准备失败",
        "check queue · {} ahead" => "排队校验 · 前面 {} 项",
        "check · {} ahead" => "校验 · 前面 {} 项",
        "check +{}" => "校验 +{}",
        "starts after {}" => "排队启动 · 等 {}",
        "once {} is merged" => "等 {} 合并",
        "start queue · next" => "排队启动 · 下一项",
        "start queue · {} ahead" => "排队启动 · 前面 {} 项",
        // What the cards of an expanded column show
        "description: " => "描述：",
        "labels: " => "标签：",
        "waits for: " => "等待：",
        "step {} of {}" => "第 {} 步，共 {} 步",
        "acceptance: " => "验收标准：",
        "blocked: " => "阻塞：",
        "report: " => "完工报告：",
        "review: " => "审核：",
        "completed: " => "完成时间：",
        "returned · {}" => "已退回 · {}",
        "returned {}× · {}" => "第 {} 次退回 · {}",
        "returned {}×" => "第 {} 次退回",
        "returned" => "已退回",
        "{}×" => "{} 次",
        "rework" => "退回",
        "rework: " => "退回：",
        "returned for Rework" => "被退回返工",
        "Reviewer Agent" => "审核 Agent",
        "Reviewer Agent {}" => "审核 Agent {}",
        "automatic checks" => "自动校验",
        "you" => "你",
        "{} returned it" => "{}退回",
        "{} time" => "第 {} 次",
        // Details
        "No item selected. Use h/l and j/k to navigate." => "未选择工作项。用 h/l 和 j/k 移动。",
        "unsaved" => "未保存",
        "Unsaved Text" => "未保存的内容",
        "{} goes on from your text in {}" => "按 {} 从你写的内容继续：{}",
        "restore it first ({}), then {} goes on from your text in {}" => {
            "请先恢复它（{}），然后再按 {} 从你写的内容继续：{}"
        }
        "auto review" => "自动审核",
        "finalize" => "收尾",
        "extra files" => "额外改动",
        "start" => "启动",
        "Start Queue" => "启动队列",
        "arrived from {}, on its way into Review" => "已从 {} 送到，正在进入评审",
        "archived" => "归档",
        "yes · {} + {} restores" => "是 · 按 {} + {} 恢复",
        "description" => "描述",
        "acceptance" => "验收标准",
        "report" => "完工报告",
        "checks" => "校验",
        "goal" => "目标",
        "pending" => "当前操作",
        "blocked by" => "依赖",
        "blocks" => "被依赖",
        "parent" => "父项",
        "from" => "来源",
        "children" => "子项",
        "due" => "截止日",
        " (overdue)" => "（已超期）",
        "time" => "耗时",
        "estimate {} min · spent {} min" => "估时 {} 分钟 · 实际 {} 分钟",
        "blocked" => "阻塞",
        "by {}" => "由{}提出",
        "by -" => "提出者未知",
        "events" => "历史",
        "(none)" => "（无）",
        "workspace={} tab={} pane={} agent={} ({})" => {
            "工作区={} 标签页={} 窗格={} Agent={}（{}）"
        }
        "Meta" => "元信息",
        "History" => "历史",
        "sprint" => "冲刺",
        "labels" => "标签",
        "external_ref" => "外部引用",
        "link" => "关联",
        "last agent" => "上一个 Agent",
        "base branch" => "基础分支",
        "changes" => "改动",
        "diff: " => "改动：",
        "{} in 1 file" => "{}，1 个文件",
        "{} in {} files" => "{}，{} 个文件",
        "machine" => "机器",
        "steps" => "步骤",
        "steps: {}" => "步骤：{}",
        "stage" => "阶段",
        "{} · next: {}" => "{} · 下一步：{}",
        "acceptance and merge" => "接受并合并",
        "progress in Review: {}" => "“评审”里的进度：{}",
        "accepted" => "接受",
        "automatically" => "自动",
        "created" => "创建",
        "updated" => "更新",
        "completed" => "完成时间",
        "cycle time" => "周期时间",
        // What the program writes into the history
        "agent working" => "Agent 正在工作",
        "agent blocked" => "Agent 等待确认",
        "agent stopped without a Completion Report" => "Agent 没有报告完工就停下了",
        "agent exited without a Completion Report" => "Agent 没有报告完工就退出了",
        "changed: {}" => "修改了：{}",
        "changed by an agent: {}" => "由 Agent 修改：{}",
        "merge commit {} also changes files that had no conflict: {}; see `{}`" => {
            "合并提交 {} 还改了没有冲突的文件：{}；查看：`{}`"
        }
        "merge commit {} also changes files that had no conflict: {} and {} more; see `{}`" => {
            "合并提交 {} 还改了没有冲突的文件：{}，另有 {} 个；查看：`{}`"
        }
        "{} · {} and {} more" => "{} · {}，另有 {} 个",
        "{} pushed it to {} at {}" => "由 {} 推送到 {}，提交 {}",
        "an agent of {} pushed it to {} at {}" => "由 {} 的 Agent 推送到 {}，提交 {}",
        ", " => "、",
        "reviewer {}" => "审核者 {}",
        "reviewer {}: {}" => "审核者 {}：{}",
        "reviewer {} is {}, because {} has used {}% of its 5-hour quota, which is renewed at {}" => {
            "审核者 {} 用的是 {}，因为 {} 的 5 小时额度已用 {}%，{} 恢复"
        }
        "reviewer {} is {}, because {} has used {}% of its weekly quota, which is renewed at {}" => {
            "审核者 {} 用的是 {}，因为 {} 的每周额度已用 {}%，{} 恢复"
        }
        "reviewer {} is {}, because {} has used {}% of its quota, which is renewed at {}" => {
            "审核者 {} 用的是 {}，因为 {} 的额度已用 {}%，{} 恢复"
        }
        "reviewer {} is {}, because {} has too little of its quota left" => {
            "审核者 {} 用的是 {}，因为 {} 剩下的额度不够"
        }
        "{} has used {}% of its 5-hour quota, which is renewed at {}" => {
            "{} 的 5 小时额度已用 {}%，{} 恢复"
        }
        "{} has used {}% of its weekly quota, which is renewed at {}" => {
            "{} 的每周额度已用 {}%，{} 恢复"
        }
        "{} has used {}% of its quota, which is renewed at {}" => "{} 的额度已用 {}%，{} 恢复",
        "{} has too little of its quota left" => "{} 剩下的额度不够",
        "{} ({} if its quota is short)" => "{}（额度不够时用 {}）",
        "{} had used up its quota before a verdict" => "{} 还没有给出结论，额度就用完了",
        "reviewer {} exited without a verdict" => "审核者 {} 没有给出结论就退出了",
        "the item was reported again" => "工作项又报告了完工",
        "{} ahead" => "前面 {} 项",
        "dispatched again by the main machine of its board" => "看板的主机又派发了一次",
        "taken out of the Merge Queue" => "已从合并队列中移出",
        "waits for {}" => "等 {}",
        "waits until {} is merged into {}" => "等 {} 合并进 {}",
        "waits until In Progress has room" => "等“进行中”有空位",
        "a human started it before its turn" => "还没有轮到，人就启动了它",
        "starting its agent was interrupted" => "启动 Agent 时被中断",
        "{}, which it waited for, was cancelled" => "它等待的 {} 已取消",
        "{}, which it waited for, was archived before it was Done" => {
            "它等待的 {} 还没有完成就已归档"
        }
        "{}, which it waited for, was moved to another board before it was Done" => {
            "它等待的 {} 还没有完成就已转移到另一个看板"
        }
        "a human went on with it before its turn" => "还没有轮到，人就继续处理了",
        "{} tests it on top of {}, at {}" => "{} 把它和 {} 合在一起测试，后者在提交 {}",
        "its tests have passed on top of {}" => "和 {} 合在一起，测试已通过",
        "{} was not merged" => "{} 没有合并",
        "{} has new commits" => "{} 有了新提交",
        "{} is not what it was tested with" => "{} 和测试时用的不一样",
        "it does not wait to be merged any more" => "它不再等待合并",
        "its finalizer is gone" => "它的收尾 Agent 不在了",
        "starting its finalizer was interrupted" => "启动它的收尾 Agent 时被中断",
        "its finalizer had not started when its turn came" => "轮到它时，它的收尾 Agent 还没有启动",
        "its checkout is gone" => "它的检出目录不在了",
        "config.toml cannot be read" => "config.toml 无法读取",
        "it is not accepted automatically any more" => "不再自动接受它",
        "starting its Finalizer was interrupted" => "启动收尾 Agent 时被中断",
        "a human went on without its verdict" => "人没有等它的结论就继续了",
        "reviewer {} approved it" => "审核者 {} 已通过",
        "reviewer {} approved commit {}" => "审核者 {} 已通过提交 {}",
        "{}/{} DoD checks passed" => "完成定义的校验通过 {}/{}",
        "{} has reported {} for an earlier dispatch; it is kept at {}: {}" => {
            "{} 为之前的一次派发报告了 {}，提交保留在 {}：{}"
        }
        "the report from {} cannot be used: {}" => "{} 的完工报告无法使用：{}",
        "{}/{} DoD checks passed; failed: {}" => "完成定义的校验通过 {}/{}；未通过：{}",
        "{}/{} DoD checks passed on {}" => "完成定义的校验通过 {}/{}，提交 {}",
        "{}/{} DoD checks passed on {}; failed: {}" => {
            "完成定义的校验通过 {}/{}，提交 {}；未通过：{}"
        }
        "{}/{} DoD checks passed; failed: {}; not run: {}" => {
            "完成定义的校验通过 {}/{}；未通过：{}；{} 条没有运行"
        }
        "{}/{} DoD checks passed on {}; failed: {}; not run: {}" => {
            "完成定义的校验通过 {}/{}，提交 {}；未通过：{}；{} 条没有运行"
        }
        "{}/{} DoD checks passed; not run: {}" => "完成定义的校验通过 {}/{}；{} 条没有运行",
        "{}/{} DoD checks passed on {}; not run: {}" => {
            "完成定义的校验通过 {}/{}，提交 {}；{} 条没有运行"
        }
        // Standup, Sprint Review and Retrospective
        "Yesterday" => "昨天",
        "Today" => "今天",
        "Blockers" => "阻塞",
        "none" => "无",
        "{} (on {})" => "{}（在 {} 上）",
        "blocked by human" => "由人提出的阻塞",
        "blocked by agent" => "由 Agent 提出的阻塞",
        "{} for {}" => "{}，已持续 {}",
        "{}: {}" => "{}：{}",
        "{}m" => "{} 分钟",
        "{}h" => "{} 小时",
        "{}h {}m" => "{} 小时 {} 分钟",
        "{}d {}h" => "{} 天 {} 小时",
        "Dates: {} → {} ({})" => "日期：{} → {}（{}）",
        "Dates: {} → {}" => "日期：{} → {}",
        "State: {}" => "状态：{}",
        "Goal: {}" => "目标：{}",
        "Product Goal: {}" => "产品目标：{}",
        "Sprint Goal: {}" => "冲刺目标：{}",
        "Goal items done: {}/{}" => "已完成的目标项：{}/{}",
        "Goal outcome: {}" => "目标达成：{}",
        "Increment tag: `{}`" => "增量的 tag：`{}`",
        "Increment" => "增量",
        "{} item(s), {} points meet the Definition of Done." => {
            "{} 个工作项（{} 点）满足完成定义。"
        }
        "Nothing meets the Definition of Done yet." => "还没有工作项满足完成定义。",
        "Not in the Increment" => "不属于增量",
        "Done, but not meeting the Definition of Done; \
         these must not be presented as part of the Increment." => {
            "已完成，但不满足完成定义；不能作为增量的一部分展示。"
        }
        "Definition of Done not met: {}" => "不满足完成定义：{}",
        "accepted with --force; the Definition of Done was not checked" => {
            "用 --force 接受；没有检查完成定义"
        }
        "Not done" => "未完成",
        "Feedback" => "反馈",
        "{} open, {} dealt with." => "{} 条未处理，{} 条已处理。",
        "None recorded. Add it with `sprint review --feedback \"...\"`; \
         each entry becomes a Product Backlog item." => {
            "还没有记录。用 `sprint review --feedback \"...\"` 添加；每条反馈会成为一个 Product Backlog 项。"
        }
        " ({} pts)" => "（{} 点）",
        " · merged `{}` @ `{}`" => " · 已合并 `{}` @ `{}`",
        " · merged `{}`" => " · 已合并 `{}`",
        "Capacity: {} points" => "容量：{} 点",
        "Committed: {} points" => "承诺点数：{} 点",
        "Committed: -" => "承诺点数：-",
        "Velocity: {} points ({})" => "速率：{} 点（{} 项）",
        "Remaining at close: {} points" => "关闭时剩余：{} 点",
        "Completed items:" => "已完成的工作项：",
        "Returned to the Product Backlog when the sprint ended:" => {
            "冲刺结束时返回 Product Backlog 的工作项："
        }
        "{} — was {}" => "{} — 当时为“{}”",
        "Time in each stage" => "各阶段耗时",
        "{} across {} item(s), longest {} ({})" => "{}，涉及 {} 个工作项，最长 {}（{}）",
        "Open action items from earlier retrospectives" => "往期回顾中未完成的行动项",
        " (from {})" => "（来自 {}）",
        "Nothing was returned from Review." => "没有工作项从评审退回。",
        "{} return(s) from Review:" => "从评审退回 {} 次：",
        "by {}: {}" => "由{}退回：{}",
        "human" => "人",
        // With the blanks that it needs between Chinese characters.
        "agent" => " Agent ",
        "Impediments" => "阻塞记录",
        "Nothing was blocked." => "没有工作项被阻塞。",
        "{} blocked period(s), {} in total:" => "阻塞 {} 次，共 {}：",
        "{} by {}" => "{}，由{}提出",
        " · escalated {}×" => " · 已升级 {} 次",
        "What went well" => "做得好的地方",
        "What to improve" => "需要改进的地方",
        // Follow-ups
        "Follow-ups" | "follow-ups" => "遗留事项",
        "{} open" => "{} 条未处理",
        "Developer Agent" => "实现 Agent",
        "open" => "未处理",
        "filed as {}" => "已转为 {}",
        "dismissed" => "不处理",
        "follow-up #{} of {}" => "遗留事项 #{}，来自 {}",
        "Agents have not left anything for later." => "Agent 还没有留下要以后处理的内容。",
        "No follow-up is open." => "没有未处理的遗留事项。",
        // Burndown
        "Burndown" => "燃尽图",
        "Cumulative flow" => "累积流图",
        "Flow" => "流动",
        "Stage" => "阶段",
        "Median" => "中位数",
        "Average" => "平均",
        "Longest" => "最长",
        "Development" => "开发",
        "Dev" => "开发",
        "Review & rework" => "审查与返工",
        "Merge & queue" => "合并与排队",
        "Merge" => "合并",
        "Total" => "总计",
        "By machine" => "按机器",
        "No completed items." => "没有完成的工作项。",
        "Merge capacity" => "合并能力",
        "Machine: {} · Done: {}" => "机器：{} · 完成：{}",
        "Average gap ({} gap(s)): {}" => "平均间隔（{} 段）：{}",
        "Merges per hour: {}" => "每小时可合并：{}",
        "Average items in progress: {}" => "同时在进行的平均项数：{}",
        "Swimlanes" => "泳道图",
        "by kind" => "按类型",
        "by label" => "按标签",
        "by agent" => "按 Agent",
        "by machine" => "按机器",
        "unlabeled" => "未标记",
        "unassigned" => "未分配",
        "No items to show." => "没有可显示的工作项。",
        "No items here match the filter." => "这里没有匹配过滤条件的工作项。",
        "Swimlanes need a wider window." => "窗口太窄,无法显示泳道图。",
        "No status history yet. Items appear once they are in the sprint." => {
            "尚无状态历史。工作项进入冲刺后才会出现。"
        }
        "capacity" => "容量",
        "remaining" => "剩余",
        "ideal" => "理想",
        "today" => "今天",
        "done" => "已完成",
        "… +{} lanes" => "… 还有 {} 个泳道",
        "No snapshots recorded. Run `herdr-scrum report snapshot` while the sprint is active." => {
            "尚无快照。请在冲刺进行时运行 `herdr-scrum report snapshot`。"
        }
        // Dialogs
        " +{} more" => " 还有 {} 个",
        "… {} more" => "… 还有 {} 项",
        "Accept {} as Done?" => "接受 {} 为完成？",
        "review ✓" => "审核 ✓",
        "review ✗" => "审核 ✗",
        "check ✓" => "校验 ✓",
        "check ✗" => "校验 ✗",
        "check on {} ✓" => "在 {} 上校验 ✓",
        "check on {} ✗" => "在 {} 上校验 ✗",
        "`{}` exit {}" => "`{}` 退出码 {}",
        "`{}` did not finish" => "`{}` 没有运行完",
        "`{}` failed on {}" => "`{}` 失败，机器：{}",
        "{} pts" => "{} 点",
        "from {}" => "来自 {}",
        "{}, from {}" => "{}，来自 {}",
        " Move {} · from {} " => " 移动 {} · 从“{}” ",
        // Overlay titles and buttons
        "New item" => "新建工作项",
        "Edit {}" => "编辑 {}",
        "Edit on the board" => "在看板里编辑",
        "Start sprint" => "开始冲刺",
        "Plan sprint" => "计划冲刺",
        "Confirm Done" => "确认完成",
        "Review in progress" => "审核进行中",
        "Merge in progress" => "合并进行中",
        "Waiting to be merged" => "等待合并",
        "Waiting to be started" => "等待启动",
        "Starting its agent" => "正在启动 Agent",
        "Not in the start queue any more" => "已不在启动队列里",
        "Its agent starts by itself once every dependency is Done and In Progress has room." => {
            "依赖全部完成，而且“进行中”有空位时，它的 Agent 会自动启动。"
        }
        "If you cancel it, the item stays Ready. You can start or queue it again." => {
            "取消后，工作项留在“就绪”。你可以重新启动它，或再让它排队。"
        }
        "Cancel the start?" => "确定取消启动？",
        "Queue" => "队列",
        "Machine" => "机器",
        "Waiting for" => "已等待",
        "The board merges one item at a time. This one follows by itself when it is its turn." => {
            "看板一次只合并一项。轮到这一项时会自动开始。"
        }
        "Review is over" => "审核已结束",
        "Merge is over" => "合并已结束",
        "Reviewer" => "审核者",
        "Running for" => "已进行",
        "less than a minute" => "不到 1 分钟",
        "Outcome" => "结果",
        "If you cancel it, the item stays in Review. You can then have it reviewed, accept it or return it." => {
            "取消后，工作项留在“评审”。你可以重新请人审核、接受或退回它。"
        }
        "Automatic Review leaves the item to you then." => {
            "自动审核随后不再处理它，由你决定下一步。"
        }
        "There is nothing to cancel any more." => "已经没有需要取消的操作。",
        "Cancel the review?" => "确定取消审核？",
        "Cancel the merge?" => "确定取消合并？",
        "Take it out of the queue?" => "确定取消排队？",
        "Rename board" => "重命名看板",
        "Edit sprint" => "编辑冲刺",
        "Close sprint" => "关闭冲刺",
        "Unlink" => "解除关联",
        "Help · keys and marks" => "帮助 · 键位与标记",
        "Sprint plan preview" => "冲刺计划预览",
        "Sprint history" => "冲刺历史",
        "Standup" => "站会",
        "Block" => "阻塞",
        "Unblock" => "解除阻塞",
        "Link" => "关联",
        "read-only" => "只读",
        "Message:" => "消息:",
        "Message" => "消息",
        "Message · planner is thinking…" => "消息 · 规划器思考中…",
        "You: " => "你: ",
        "Planner: " => "规划器: ",
        "Unlink {}?" => "解除 {} 的关联?",
        "Move {} marked item(s)" => "移动 {} 个标记项",
        "Start {} marked item(s)" => "启动 {} 个标记项",
        "Dry run prompt" => "试运行简报",
        "This clears workspace, pane and agent." => "这会清除工作区、窗格与 Agent 关联。",
        "last 24h" => "最近 24 小时",
        "Close {}?" => "关闭 {}?",
        "{} done item(s) · {} points counted as velocity" => "{} 个已完成项 · {} 点计入速率",
        "{} unfinished item(s) return to the backlog" => "{} 个未完成项返回 Backlog",
        "{} of them are taken back from other machines, whose agents stop" => {
            "其中 {} 个从其他机器收回，那里的 Agent 会停下"
        }
        "{} archived item(s) stay archived ({} points)" => "{} 个已归档项保持归档({} 点)",
        "Current work" => "当前工作",
        "All items" => "全部工作项",
        "Sprint {} ({})" => "冲刺 {}（{}）",
        "viewing: {}" => "正在查看：{}",
        "switched to {}" => "已切换到 {}",
        "switch to {}: {}" => "切换到 {}：{}",
        "Board deleted" => "看板已删除",
        "Board left" => "已退出看板",
        "{} is not shown on this computer any more. It is still on its main machine." => {
            "这台电脑不再显示 {}。它还在主机上。"
        }
        "{} has been deleted, with all its items." => "{} 已被删除，工作项也一起删除了。",
        "This window does not show or change anything for it any more." => {
            "这个窗口不再显示或修改它的内容。"
        }
        "You can go on with another board." => "你可以打开别的看板。",
        "There is no other board." => "没有别的看板。",
        "the shortcut may not find this board: {}" => "快捷键可能找不到这个看板：{}",
        "the shortcut may still lead here: {}" => "快捷键可能仍会带来这个窗口：{}",
        "backup: {}" => "备份：{}",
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
        "[ Queue ]" => "[ 排队 ]",
        "[ Link ]" => "[ 关联 ]",
        "[ Return for rework ]" => "[ 退回返工 ]",
        "Rework" => "返工",
        "To: {} (still running)" => "发给：{}（仍在运行）",
        "To: the agent on {}" => "发给：{} 上的 Agent",
        "To: a new agent on another machine, because {} is away" => {
            "发给：另一台机器上新启动的 Agent，因为 {} 已离开"
        }
        "To: a new agent, with all earlier reasons" => "发给：新启动的 Agent，附历次退回原因",
        "To: its agent, or a new one if {} finds none" => {
            "发给：它的 Agent；主机 {} 找不到时启动新的"
        }
        "To: a new agent, with all earlier reasons ({} is another agent)" => {
            "发给：新启动的 Agent，附历次退回原因（{} 是另一个 Agent）"
        }
        "(empty)" => "（空）",
        "(empty: type the reason, or write it in $EDITOR)" => {
            "（空：直接输入原因，或在 $EDITOR 中编写）"
        }
        "[ Start sprint ]" => "[ 开始冲刺 ]",
        "[ Schedule sprint ]" => "[ 计划冲刺 ]",
        "[ Save sprint ]" => "[ 保存冲刺 ]",
        // Status messages
        "no item selected" => "未选择工作项",
        "no item needs you now" => "现在没有轮到你的工作项",
        "what needs you is in a column that is not shown" => "轮到你的工作项所在的列没有显示",
        "filter cleared to show {}" => "已清除过滤，以显示 {}",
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
        "{} is worked on in the Herdr session {}" => "{} 的 Agent 在 Herdr 会话 {} 里",
        "{}: its Herdr session {} has ended, and it has no worktree" => {
            "{} 所在的 Herdr 会话 {} 已结束，它也没有 worktree"
        }
        "assigned to {}" => "分配给 {}",
        "reassigned from {} to {}" => "从 {} 改派给 {}",
        "no longer assigned to {}" => "不再分配给 {}",
        "the main machine of the board says so" => "看板的主机上已经如此",
        "the main machine of the board says so; {} stays here: {}" => {
            "看板的主机上已经如此；{} 留在这里：{}"
        }
        "taken back from {}" => "从 {} 收回",
        "taken back from {}, which is away; it goes on elsewhere" => {
            "从 {} 收回：它已离开，转给其他机器接着做"
        }
        "taken back from {}, which has been offline for {}; it goes on elsewhere" => {
            "从 {} 收回：它已离线 {}，转给其他机器接着做"
        }
        "from {} to {}, with the work as of {}" => "从 {} 转到 {}，接着 {} 的进度",
        "from {} to {}, with what was committed by {}; what was not committed was too large to \
         send and is only on {}" => {
            "从 {} 转到 {}，接着 {} 之前提交的进度；没有提交的改动太大，没有传过来，只在 {} 上"
        }
        "from {} to {}; nothing of what was done on {} is saved, so that is begun anew" => {
            "从 {} 转到 {}；{} 上做的没有存下，所以从头做"
        }
        "from {} to {}; no agent had started on {}" => "从 {} 转到 {}；{} 上还没有启动 Agent",
        "the work from {} is on the branch {}, at {}" => "{} 上做的已放到分支 {}，提交为 {}",
        "the work from {} is on the branch {}, at {}; what was not committed is kept at {}" => {
            "{} 上做的已放到分支 {}，提交为 {}；没有提交的改动保存在 {}"
        }
        "the work from {} is kept at {}; the branch {} stays as it is, because it has commits that are not part of that work" => {
            "{} 上做的保存在 {}；分支 {} 没有动，因为它有不属于那份工作的提交"
        }
        "the work from {} is kept at {}; the branch {} stays as it is: {}" => {
            "{} 上做的保存在 {}；分支 {} 没有动：{}"
        }
        "the main machine of the board took it back" => "看板的主机把它收回了",
        "the tab of {} stays open in the Herdr session {}"
        | "the tabs of {} stay open in the Herdr session {}" => {
            "{} 的标签页留在 Herdr 会话 {} 里，没有关闭"
        }
        "ended what an agent had left running: {}" => "已结束 Agent 留下的程序：{}",
        "an agent has left programs running that cannot be ended: {}" => {
            "Agent 留下的这些程序结束不了，仍在运行：{}"
        }
        "still running, because it is not certain that an agent of the item has started them: {}" => {
            "这些程序仍在运行，因为不能确定是这个工作项的 Agent 启动的：{}"
        }
        "{} marked" => "已标记 {} 项",
        "selection cleared" => "已清除选择",
        "nothing to undo" => "没有可撤销的操作",
        "no items marked" => "没有已标记的工作项",
        "mark items with {} before archiving" => "归档前请先用 {} 标记工作项",
        "move cancelled" => "已取消移动",
        "rework: check the reason, then send it" => "返工：请核对原因，然后发送",
        "rework: a reason is required" => "返工：必须填写原因",
        "rework cancelled" => "已取消返工",
        "returning {} for rework…" => "正在把 {} 退回返工…",
        "{} is Ready again and first in the start queue: {} is away, so another machine goes on \
         with it" => "{} 已回到“就绪”，排在启动队列最前面：{} 已离开，由另一台机器接着做",
        // The list behind `⋯ More`
        "closed the list: {} is no longer selected" => "已关闭列表：选中的已经不是 {}",
        "closed the list: something else is selected by now" => {
            "已关闭列表：现在选中的已经是别的内容"
        }
        "closed the list: other items are marked by now" => "已关闭列表：标记的工作项已经变了",
        "closed the list: something else is open by now" => {
            "已关闭列表：现在打开的已经是别的内容"
        }
        // What a click asks first
        "Please confirm" => "请确认",
        "Remove" => "移除",
        "nothing was done: something else is open by now" => "没有执行：现在打开的已经是别的内容",
        "{} item(s)" => "{} 个工作项",
        "Archive {}?" => "归档 {}？",
        "Restore {}?" => "恢复 {}？",
        "Restore {} and archive {}?" => "恢复 {}，并归档 {}？",
        "Put {} into {}?" => "把 {} 加入 {}？",
        "Return {} to the backlog?" => "把 {} 移回 Backlog？",
        "Move {} to {}?" => "把 {} 移动到 {}？",
        "Assign {} to {}?" => "把 {} 分配给 {}？",
        "Cancel the assignment of {}?" => "取消 {} 的分配？",
        "Is {} back? It gets items again then." => "{} 回来了吗？之后会重新给它分配工作项。",
        "Let {} depend on {}?" => "让 {} 依赖 {}？",
        "Let {} no longer depend on {}?" => "让 {} 不再依赖 {}？",
        "Make an item of follow-up #{}?" => "把遗留事项 #{} 转为工作项？",
        "Dismiss follow-up #{}?" => "不处理遗留事项 #{}？",
        "Write the standup into a file?" => "把站会内容写入文件？",
        "Write the document of the Sprint Review?" => "写入冲刺评审的文档？",
        "Add this feedback to the Product Backlog?" => "把这条反馈加入 Product Backlog？",
        "Write the document of the Retrospective?" => "写入回顾的文档？",
        "Have the planner draft the notes?" => "让规划器起草笔记？",
        "Send this message to the planner?" => "把这条消息发给规划器？",
        "Have the planner write the plan?" => "让规划器生成计划？",
        "Clear the chat with the planner, and what is not sent yet?" => {
            "清空和规划器的对话，以及还没发送的内容？"
        }
        "Start {}?" => "启动 {}？",
        "Start the review of {}?" => "启动对 {} 的审核？",
        "Put {} in the queue?" => "把 {} 加入队列？",
        "Create this item?" => "新建这个工作项？",
        "Link {}?" => "关联 {}？",
        "Return {} for rework?" => "把 {} 退回返工？",
        "Send this message to the agent of {}?" => "把这条消息发给 {} 的 Agent？",
        "Block {}?" => "阻塞 {}？",
        "Unblock {}?" => "解除 {} 的阻塞？",
        "Rename the board to {}?" => "把看板改名为 {}？",
        "Start this sprint?" => "开始这个冲刺？",
        "Plan this sprint?" => "计划这个冲刺？",
        "Save the changes to this sprint?" => "保存对这个冲刺的修改？",
        "Save how {} looks?" => "保存 {} 的别名和颜色？",
        "Save the changes to {}?" => "保存对 {} 的修改？",
        "Edit {}?" => "编辑 {}？",
        "Edit {}? The editor is {}: without a keyboard you cannot save there or come back to the board." => {
            "编辑 {}？编辑器是 {}：没有键盘就不能在里面保存，也回不到看板。"
        }
        "Edit this text?" => "编辑这段文字？",
        "Edit the draft first" => "先编辑草稿",
        "{} This opens {}. Without a keyboard you cannot save there or come back to the board." => {
            "{}会打开 {}。没有键盘就不能在里面保存，也回不到看板。"
        }
        // Machines that are sent away
        "Take a machine out" => "机器离开",
        // The alias and the colour of a machine
        "Machines" => "机器",
        "Alias and colour" => "别名和颜色",
        "[ Alias and colour ]" => "[ 别名和颜色 ]",
        "[ Close ]" => "[ 关闭 ]",
        "[ Save ]" => "[ 保存 ]",
        "[ Cancel ]" => "[ 取消 ]",
        "Alias and colour of {}" => "{} 的别名和颜色",
        "Alias" => "别名",
        "Colour" => "颜色",
        "automatic" => "自动",
        "from the list, or # and six digits, such as #208090" => {
            "从列表里选，或输入 # 和六位数字，例如 #208090"
        }
        "without an alias, the board shows {}" => "不填别名时，看板显示 {}",
        "all boards show it like this" => "所有看板都这样显示",
        "this terminal cannot show it, so the board gives the machine another colour" => {
            "这个终端显示不了这种颜色，看板会给这台机器换一种"
        }
        "choose a machine from the list first" => "请先在列表里选一台机器",
        "{} looks as before" => "{} 的别名和颜色没有改",
        "saved the alias and the colour of {}" => "已保存 {} 的别名和颜色",
        "items are assigned to machines, and aliases and colours are set, on the main machine {}" => {
            "给工作项分配机器、设置机器的别名和颜色，都要在主机 {} 上进行"
        }
        "there is no machine {}; there are: {}" => "没有名为 {} 的机器；已有：{}",
        "the alias is empty" => "别名是空的",
        "the alias has characters that cannot be shown" => "别名里有无法显示的字符",
        "the alias is {} columns wide; there is room for {}" => "别名宽 {} 列，最多 {} 列",
        "{} is already the alias of {}" => "{} 已经是 {} 的别名",
        "{} is the name of another machine" => "{} 是另一台机器的名称",
        "{} is no colour; a number needs six digits, such as #208090" => {
            "{} 不是颜色；要写满六位数字，例如 #208090"
        }
        "nothing was written, because config.toml has a mistake already, in line {}: {}" => {
            "没有写入，因为 config.toml 第 {} 行已经有错误：{}"
        }
        "Take it out" => "让它离开",
        "It is back" => "它回来了",
        "Send away" => "离开",
        "Hand over" => "转交",
        "Keep them there" => "留在那里做完",
        "Send {} away?" => "让 {} 离开？",
        "away since {}" => "{} 起离开",
        "away since {}, finishes its items" => "{} 起离开，手上的做完",
        "back since {}" => "{} 起恢复联网",
        "the queue chooses {} again after 5 minutes online" => {
            "{} 连续在线满 5 分钟以后，队列才会再选它"
        }
        "{} · {} · {}" => "{} · {} · {}",
        "no agent has started yet" => "还没有启动 Agent",
        "These stay on {} and are finished there:" => "这些留在 {} 上做完：",
        "These stay on {} and are finished there, because no other machine takes items this \
         hard:" => "这些留在 {} 上做完，因为没有别的机器接受这么难的：",
        "These stay on {} and are finished there, because no other machine gets new items of the \
         board:" => "这些留在 {} 上做完，因为没有别的机器接这个看板的新工作项：",
        "These go on at another machine, which the start queue chooses. {} is asked for what is \
         not saved here yet, which takes two minutes at most:" => {
            "这些转给其他机器接着做，由启动队列选机器。先向 {} 要还没有存到这里的进度，\
             最多两分钟："
        }
        "These go on at another machine, which the start queue chooses, with what is saved here. \
         Whatever else was done stays on {}:" => {
            "这些转给其他机器接着做，由启动队列选机器，从存在这里的进度开始。其余的改动留在 {} 上："
        }
        "No item is being worked on at {}." => "{} 上没有正在做的工作项。",
        "In Review, and stay there: {}." => "在“评审”里的留在那里：{}。",
        "In Review, and stay there: {}. If one is returned in the meantime, another machine does \
         the rework." => {
            "在“评审”里的留在那里：{}。离开期间被退回返工的，由另一台机器来做。"
        }
        "In Review, and stay there: {}. If one is returned in the meantime, it goes back to {}, \
         because no other machine could do the rework." => {
            "在“评审”里的留在那里：{}。离开期间被退回返工的仍然回到 {}，因为没有别的机器能做。"
        }
        "Assigned to {} in the start queue, and wait until it is back: {}." => {
            "指定给 {}、还在排队的等它回来：{}。"
        }
        "{} gets no new items until it is back." => "回来之前，{} 不再得到新的工作项。",
        "{} is back and gets items again" => "{} 回来了，会再得到工作项",
        "{} gets no new items; it finishes what it has" => {
            "{} 不再得到新的工作项，手上的留在那里做完"
        }
        "{} is away and gets no items" => "{} 已离开，不会得到工作项",
        "{} is away; on their way to another machine: {}" => {
            "{} 已离开；正在转给其他机器：{}"
        }
        "{} is away; on their way to another machine: {}; finished there: {}" => {
            "{} 已离开；正在转给其他机器：{}；留在那里做完：{}"
        }
        "the background timer does not run; `herdr-scrum watch install` starts it" => {
            "后台定时器没有运行；用 `herdr-scrum watch install` 启动"
        }
        "{} is back In Progress; {} goes on with it" => "{} 已回到进行中，由 {} 继续",
        "{} is offline; it gets the reason once it is back" => {
            "{} 离线；恢复连接后会收到原因"
        }
        "the linked agent of {} is gone; {} is another agent, so a new one gets the reason" => {
            "{} 关联的 Agent 已经不在；{} 是另一个 Agent，所以改由新启动的 Agent 接收退回原因"
        }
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
        "flow closed" => "已关闭流动窗口",
        "swimlane closed" => "已关闭泳道图",
        "sprint history closed" => "已关闭冲刺历史",
        "cancelled column shown" => "已显示已取消列",
        "cancelled column hidden" => "已隐藏已取消列",
        "hidden: {}" => "已隐藏：{}",
        "hidden: {} (+{})" => "已隐藏：{}（另有 {} 列）",
        "hidden: {} column" => "已隐藏：{} 列",
        "hidden: {} columns" => "已隐藏：{} 列",
        "archived column shown" => "已显示已归档列",
        "archived column hidden" => "已隐藏已归档列",
        "historical sprint is read-only · V → All items to edit" => {
            "历史冲刺为只读 · 按 V 选择“全部工作项”再编辑"
        }
        "some marked items are not visible; reload with r" => "部分标记项不可见;按 r 刷新",
        "the marked items have no legal move in common" => "已标记项没有共同的合法流转",
        "{} is archived; restore it first ({})" => "{} 已归档；请先恢复它（{}）",
        "{} is no longer available" => "{} 已不可用",
        "{}: {}…" => "{}：{}…",
        // The planner and its plan
        "Describe what this sprint should achieve. I will ask clarifying questions. \
         Once they are answered, generate the plan." => {
            "请描述这个冲刺要达成什么。我会提问来澄清需求；问题都回答之后，就可以生成计划。"
        }
        "conversation cleared · new session" => "已清空对话 · 新会话",
        "describe your requirements before generating a plan" => "请先描述需求，再生成计划",
        "{} is active; close it from the board (X) before starting a new sprint" => {
            "{} 是活跃冲刺；请先在看板上关闭它（X），再开始新冲刺"
        }
        "{} is active; close it from the board (X), then generate the plan again" => {
            "{} 是活跃冲刺；请先在看板上关闭它（X），再重新生成计划"
        }
        "drafting the sprint plan…" => "正在起草冲刺计划…",
        "planner error: {}" => "规划器出错：{}",
        "sprint plan ready · {} items · {} points · preview below" => {
            "冲刺计划已就绪 · {} 项 · {} 点 · 预览见下方"
        }
        "sprint plan ready · {} items · {} points · requirements doc included · preview below" => {
            "冲刺计划已就绪 · {} 项 · {} 点 · 含需求文档 · 预览见下方"
        }
        "the planner did not include a requirements document; \
         refine the conversation and generate the plan again to get one" => {
            "规划器没有附上需求文档；如果需要，请补充对话后重新生成计划"
        }
        "could not read the plan: {}. Refine the conversation and generate the plan again." => {
            "无法读取计划：{}。请补充对话后重新生成计划。"
        }
        "this board has no repository root, so the requirements document cannot be saved" => {
            "这个看板没有仓库根目录，无法保存需求文档"
        }
        "could not save the requirements document: {}" => "无法保存需求文档：{}",
        "could not create the sprint: {}" => "无法创建冲刺：{}",
        "plan preview closed · refine it and generate the plan again" => {
            "已关闭计划预览 · 可以补充对话后重新生成计划"
        }
        " New sprint · {} · describe requirements " => " 新冲刺 · {} · 请描述需求 ",
        "Timebox  {} days  ·  {} items  ·  {} points" => "时间盒  {} 天  ·  {} 项  ·  {} 点",
        "⚠ {} is active; close it before creating this sprint" => {
            "⚠ {} 是活跃冲刺；创建这个冲刺前请先关闭它"
        }
        "reuse {}  " => "移入 {}  ",
        "id {}  " => "编号 {}  ",
        "  depends on {}" => "  依赖 {}",
        // Status messages: closed and cancelled overlays
        "standup closed" => "已关闭站会",
        "details closed" => "已关闭详情",
        "dependencies closed" => "已关闭依赖清单",
        "the assignment stays as it is" => "分配没有改变",
        "the board has no other item to depend on" => "看板里没有其他可以依赖的工作项",
        "{} now depends on {}" => "{} 现在依赖 {}",
        "{} no longer depends on {}" => "{} 不再依赖 {}",
        "not added: {} already depends on {}, directly or through other items, \
         so each would wait for the other" => {
            "没有添加：{} 已经直接或间接依赖 {}，再加上就会互相等待"
        }
        "dry run preview closed" => "已关闭试运行预览",
        "sprint review closed" => "已关闭冲刺评审",
        "sprint planner closed · G to reopen" => "已关闭冲刺规划器 · 按 G 重新打开",
        "done cancelled" => "已取消接受",
        "unlink cancelled" => "已取消解除关联",
        "start cancelled" => "已取消启动",
        "link cancelled" => "已取消关联",
        "prompt cancelled" => "已取消发送消息",
        "note cancelled" => "已取消填写",
        "rename cancelled" => "已取消重命名",
        "new item cancelled" => "已取消新建工作项",
        "start sprint cancelled" => "已取消开始冲刺",
        "sprint edit cancelled" => "已取消编辑冲刺",
        "close sprint cancelled" => "已取消关闭冲刺",
        // Status messages: items
        "new item: type a title" => "新建工作项：请输入标题",
        "new item: title is required" => "新建工作项：必须填写标题",
        "new item: points must be 0..=100" => "新建工作项：点数必须在 0 到 100 之间",
        "new item: no active sprint" => "新建工作项：无活跃冲刺",
        "created {} {}" => "已新建 {} {}",
        "create: {}" => "新建工作项：{}",
        "rename board: type a name" => "重命名看板：请输入名称",
        "rename: name is required" => "重命名：必须填写名称",
        "board renamed to {}" => "看板已重命名为 {}",
        "this board has followed its repository here from {}"
            => "看板已随仓库移到这里，原位置：{}",
        "rename: {}" => "重命名：{}",
        "{} has no link to clear" => "{} 没有可解除的关联",
        "link: provide at least one field" => "关联：请至少填写一个字段",
        "{} link updated" => "已更新 {} 的关联",
        "link: {}" => "关联：{}",
        "{} unlinked" => "已解除 {} 的关联",
        "unlink: {}" => "解除关联：{}",
        "block: type a reason" => "阻塞：请输入原因",
        "unblock: type a note" => "解除阻塞：请输入备注",
        "{} is {}; only In Progress or Review can be blocked" => {
            "{} 处于“{}”状态；只有“进行中”或“评审”状态的工作项可以阻塞"
        }
        "{} is {}; only Blocked items can be unblocked" => "{} 处于“{}”状态；只有“阻塞”状态的工作项可以解除阻塞",
        "{} blocked" => "已阻塞 {}",
        "{} unblocked" => "已解除 {} 的阻塞",
        "block: {}" => "阻塞：{}",
        "unblock: {}" => "解除阻塞：{}",
        "{} updated" => "已更新 {}",
        "edit: {}" => "编辑：{}",
        "{} not saved ({} continues, Enter shows more): {} · {}" => {
            "未保存 {}（按 {} 继续，按 Enter 查看详情）：{} · {}"
        }
        "long text updated" => "已更新长文本",
        "your text is in the form, Enter goes on from it: {}" => {
            "你写的内容在表单中，按 Enter 从那里继续：{}"
        }
        "your text is still here, a click on it goes on: {}" => {
            "你写的内容还在，点击它可以继续写：{}"
        }
        "text edit: {}" => "编辑长文本：{}",
        "focus: {}" => "跳转：{}",
        "{}: diff opened in a pane" => "已在窗格中打开 {} 的改动",
        "diff: {}" => "改动：{}",
        "view: {}" => "切换视图：{}",
        "{} is already at the top of its priority group" => "{} 已在同一优先级组的最上面",
        "{} is already at the bottom of its priority group" => "{} 已在同一优先级组的最下面",
        "{} is being started; it cannot be reordered" => "{} 正在启动，不能调整它的顺序",
        "{} is sorted by its place in the start queue; it cannot be reordered" => {
            "{} 按启动队列的先后排序，不能调整它的顺序"
        }
        "{} is sorted by how long its items have been there; they cannot be reordered" => {
            "“{}”列按进入这一列的时间排序，不能调整其中工作项的顺序"
        }
        "Review is sorted by what is dealt with first; its items cannot be reordered" => {
            "“评审”列按处理的先后排序，不能调整其中工作项的顺序"
        }
        "Done is sorted by completion time; its items cannot be reordered" => {
            "“完成”列按完成时间排序，不能调整其中工作项的顺序"
        }
        "{} moved (rank {})" => "已移动 {}（排序值 {}）",
        "rank: {}" => "排序：{}",
        "{} has no available transitions" => "{} 没有合法的流转",
        "{} -> {}" => "{} 已移到“{}”",
        "move: {}" => "移动：{}",
        "moved {} item(s) to {}" => "已把 {} 个工作项移到“{}”",
        "batch move: {}" => "批量移动：{}",
        "archived {} item(s)" => "已归档 {} 个工作项",
        "restored {} item(s)" => "已恢复 {} 个工作项",
        "{} from closed sprint(s) returned to the backlog" => "其中 {} 个来自已关闭的冲刺，已返回 Backlog",
        "{} dispatched to {}" => "{} 已派发给机器 {}",
        "archive {}: {}" => "归档 {}：{}",
        "restore {}: {}" => "恢复 {}：{}",
        "failed: {}" => "失败：{}",
        "{} archived, but clearing its link failed: {}" => "{} 已归档，但清除关联失败：{}",
        "undid {} -> {}" => "已撤销移动：{} 回到“{}”",
        "undo: {}" => "撤销：{}",
        "cannot undo: {} is now {}" => "无法撤销：{} 现在处于“{}”状态",
        "cannot undo: {} no longer exists" => "无法撤销：{} 已不存在",
        "details refreshed" => "已刷新详情",
        "refresh: {}" => "刷新：{}",
        "events: {}" => "历史：{}",
        // Status messages: agents, reviews and acceptance
        "started {} as {}" => "已为 {} 启动 Agent {}",
        "started {}" => "已启动 {}",
        "start {}: {}" => "启动 {}：{}",
        "start: {}" => "启动：{}",
        "start: agent kind is required" => "启动：必须选择 Agent 类型",
        "starting {} as {} (waiting for agent)…" => "正在为 {} 启动 Agent {}（等待它就绪）…",
        "{} prompt warning: {}" => "{} 的简报可能没有送达：{}",
        "{} (prompt warning: {})" => "{}（简报可能没有送达：{}）",
        "queued to start by itself: {}" => "已排队，之后自动启动：{}",
        "in the start queue already: {}" => "之前就在启动队列里：{}",
        "all marked items are queued already; press Esc to clear the marks, \
         then {} on an item to take it out" => {
            "标记的工作项都已经在启动队列里；先按 Esc 清除标记，再在工作项上按 {} 取消排队"
        }
        "dry run: prompt preview" => "试运行：简报预览",
        "{} is {}; only Review items can be reviewed" => "{} 处于“{}”状态；只有“评审”状态的工作项可以审核",
        "{}: the review goes on" => "{} 的审核继续进行",
        "{}: the merge goes on" => "{} 的合并继续进行",
        "{}: the start goes on" => "{} 的启动继续进行",
        "{}: it stays in the queue" => "{} 仍在启动队列里",
        "{}: it is still accepted" => "{} 仍在排队等待合并",
        "{} is accepted; {}" => "已接受 {}：{}",
        "{}: taken out of the queue; it stays in Review" => "已取消 {} 的排队；它留在“评审”",
        "{}: taken out of the queue; it stays Ready" => "已取消 {} 的排队；它留在“就绪”",
        "{}: review cancelled; it stays in Review" => "已取消 {} 的审核；它留在“评审”",
        "{}: merge cancelled; it stays in Review" => "已取消 {} 的合并；它留在“评审”",
        "{}: nothing was cancelled, the review was over already ({})" => {
            "{} 的审核已经结束（{}），没有取消任何操作"
        }
        "{}: nothing was cancelled, the merge was over already ({})" => {
            "{} 的合并已经结束（{}），没有取消任何操作"
        }
        "{}: nothing was cancelled, it had left the queue already ({})" => {
            "{} 已经离开启动队列（{}），没有取消任何操作"
        }
        "cancel: {}" => "取消：{}",
        "review: {}" => "审核：{}",
        "review: agent kind is required" => "审核：必须选择 Agent 类型",
        "starting review for {} as {} (waiting for agent)…" => "正在为 {} 启动审核者 {}（等待它就绪）…",
        "review started for {} as {}" => "已为 {} 启动审核者 {}",
        "done: item not found" => "接受：找不到工作项",
        "{} is {}; Done can only be accepted from Review" => "{} 处于“{}”状态；只有“评审”状态的工作项可以接受为“完成”",
        "accepting {} (merge/cleanup before Done)…" => "正在接受 {}（完成前先合并并清理）…",
        "finalize started for {} as {}" => "已为 {} 启动收尾 Agent {}",
        "finalize: {}" => "收尾：{}",
        "{} accepted as Done" => "已接受 {}，并移到“完成”",
        "{} has no linked agent; press s to start it or L to link one" => {
            "{} 没有关联 Agent；请按 s 启动，或按 L 关联一个"
        }
        "prompt: type a message" => "消息：请输入内容",
        "prompt: a message is required" => "消息：必须填写内容",
        "sending the message for {}…" => "正在发送给 {} 的消息…",
        "sent {} chars to {} ({})" => "已发送 {} 个字符给 {}（{}）",
        "prompt {}: {}" => "{} 的消息：{}",
        "rework: {}" => "返工：{}",
        "rework {}: {}" => "退回 {} 返工：{}",
        // Status messages: sprints, reports and the planner
        "{} is active; this form will plan the next sprint" => "{} 是活跃冲刺；这个表单用来计划下一个冲刺",
        "start sprint: set days, goal and mode" => "开始冲刺：请设置天数、目标和模式",
        "start sprint: days must be 1..={}" => "开始冲刺：天数必须在 1 到 {} 之间",
        "started {} ({} days)" => "已开始 {}（{} 天）",
        "planned {} ({} days)" => "已计划 {}（{} 天）",
        "sprint: {}" => "冲刺：{}",
        "{} is {} and read-only" => "{} {}，只能查看",
        "edit sprint: days must be 1..={}" => "编辑冲刺：天数必须在 1 到 {} 之间",
        "edit sprint: name must not be empty" => "编辑冲刺：名称不能为空",
        "updated {} ({} days)" => "已更新 {}（{} 天）",
        "edit sprint: {}" => "编辑冲刺：{}",
        "close sprint: {}" => "关闭冲刺：{}",
        "closed {}: {} done ({} pts), {} to backlog, {} archived" => {
            "已关闭 {}：{} 个已完成（{} 点），{} 个返回 Backlog，{} 个已归档"
        }
        "tagged {}" => "已打 tag {}",
        "tag: {}" => "打 tag：{}",
        "{} is {}; cannot plan it" => "{} 处于“{}”状态，不能加入冲刺",
        "{} planned into {}" => "已把 {} 加入 {}",
        "{} item(s) planned into {}" => "已把 {} 个工作项加入 {}",
        "{} item(s) returned to the backlog" => "已把 {} 个工作项移回 Backlog",
        "{} skipped: {}" => "跳过 {} 个：{}",
        "already in the sprint ({})" => "已在冲刺里（{}）",
        "{} ({})" => "{}（{}）",
        "archived ({})" => "已归档（{}）",
        "not in the sprint ({})" => "不在冲刺里（{}）",
        "none of the marked items can be planned: {}" => "标记的工作项都不能加入或移出冲刺：{}",
        "{} returned to backlog" => "{} 已返回 Backlog",
        "plan: {}" => "加入冲刺：{}",
        "sprint history: {}" => "冲刺历史：{}",
        "burndown: {}" => "燃尽图：{}",
        "cfd: {}" => "累积流图：{}",
        "flow: {}" => "流动：{}",
        "standup: {}" => "站会：{}",
        "standup refreshed" => "已刷新站会",
        "sprint review: {}" => "冲刺评审：{}",
        "sprint review refreshed" => "已刷新冲刺评审",
        "{} added to the Product Backlog" => "已把 {} 加入 Product Backlog",
        "feedback: {}" => "反馈：{}",
        "retro: {}" => "回顾：{}",
        "follow-ups: {}" => "遗留事项：{}",
        "#{} dismissed" => "#{} 已标记为不处理",
        "#{} is already filed as {}" => "#{} 已经转为 {}",
        "draft failed: {}" => "起草失败：{}",
        "write: {}" => "写入：{}",
        "sprint planner: describe requirements" => "冲刺规划器：请描述需求",
        "sprint plan ready · G to review" => "冲刺计划已就绪 · 按 G 查看",
        "started {} with {} new item(s)" => "已开始 {}，新建了 {} 个工作项",
        "started {} with {} new item(s) and {} reused" => "已开始 {}，新建了 {} 个工作项，并移入 {} 个 Backlog 项",
        "requirements: {}" => "需求文档：{}",
        // What a reload has to say
        "{} items" => "{} 项",
        "1 item" => "1 项",
        "{} commits" => "{} 个提交",
        "1 commit" => "1 个提交",
        "{} min" => "{} 分钟",
        "{} s" => "{} 秒",
        "{} not pushed" => "{}未推送",
        "pushing…" => "推送中…",
        "push failed" => "推送失败",
        "Push" => "推送",
        "Try again" => "重试",
        "Other button" => "换按钮",
        "[ Push ]" => "[ 推送 ]",
        "[ Try again ]" => "[ 重试 ]",
        "Asking the remote what it lacks…" => "正在询问远程还缺什么……",
        "Nothing is pushed before you have confirmed it." => "你确认之前不会推送任何内容。",
        "Pushing {} to {} since {}" => "正在将 {}推送到 {}，从 {} 开始",
        "Pushed {} to {}" => "已将 {}推送到 {}",
        "Merged meanwhile and not pushed yet: {}" => "期间又合并了 {}，还没有推送",
        "It goes on while you use the board, and also if you close it. The status line says what has come of it." => {
            "推送期间可以照常使用看板，关闭看板也不会中断。结果会显示在状态栏。"
        }
        "The push to {} has failed" => "推送到 {} 失败",
        "This cannot be pushed" => "现在无法推送",
        "What Git and the `pre-push` hook wrote:" => "Git 和 `pre-push` 钩子的输出：",
        "{} has all that is merged" => "{} 已有全部已合并的内容",
        "Push {} to {}?" => "将 {}推送到 {}？",
        "Address: {}" => "地址：{}",
        "Compared with {} (the first push address)" => "以 {} 为准（第一个推送地址）",
        "It is at {} there." => "远程现在是 {}。",
        "It is at {} there, and then at {}." => "远程现在是 {}，推送后是 {}。",
        "There is no such branch yet; the push creates it at {}." => {
            "远程还没有这个分支，推送会创建它，指向 {}。"
        }
        "No item of this board was merged with them." => "其中没有这个看板的工作项。",
        "With the work of {}:" => "包含 {}工作：",
        "nothing was pushed" => "没有推送",
        "pushing {} to {}; the board can be used meanwhile" => {
            "正在将 {}推送到 {}，期间可以照常使用看板"
        }
        "pushed {} to {}" => "已将 {}推送到 {}",
        "merged meanwhile and not pushed yet: {}" => "期间又合并了 {}，还没有推送",
        "the push to {} failed" => "推送到 {} 失败",
        "the push to {} failed; press {} to see why" => "推送到 {} 失败；按 {} 查看原因",
        "The settings of Git do not say where {} is pushed to. This sets it:\n  {}" => {
            "Git 的设置没有说明 {} 推送到哪里。用这条命令设置：\n  {}"
        }
        "{} cannot be asked where {} is. Git says:\n{}\n\n{}" => {
            "无法从 {} 得知 {} 的位置。Git 的输出：\n{}\n\n{}"
        }
        "{} did not answer within {}. See whether it can be reached, for example with `{}`, then try again.\n\n{}" => {
            "{} 在 {} 内没有应答。先看看能不能连上它，例如用 `{}`，然后重试。\n\n{}"
        }
        "{} on {} has {} that {} lacks, and a push never takes commits away. Merge them first, then try again:\n  {}" => {
            "{}（在 {} 上）有 {}是 {} 没有的，而推送从不去掉任何提交。先把它们合并过来，再重试：\n  {}"
        }
        "{} on {} is being changed at the moment; try again." => {
            "{}（在 {} 上）此刻正在变化，请重试。"
        }
        "The settings of Git do not push {} to {} any more. Try again to see where it goes now." => {
            "Git 的设置已经不再把 {} 推送到 {}。重试可以看到现在推送到哪里。"
        }
        "Another push of this board to {} is under way." => "这个看板已经有一次到 {} 的推送在进行。",
        "The push to {} was ended before it was done. Try again to see whether anything has arrived." => {
            "推送到 {} 的过程被中断了。重试可以看到是否有内容已经送达。"
        }
        "Nothing has arrived in {} on {}; what Git wrote says why ({}).{}" => {
            "没有内容送达 {}（在 {} 上），原因见 Git 的输出（{}）。{}"
        }
        "The push to {} on {} took longer than {} and was ended; the time of a `pre-push` hook counts as well. Try again to see whether anything has arrived." => {
            "推送到 {}（在 {} 上）超过了 {}，已被中止；`pre-push` 钩子用的时间也算在内。重试可以看到是否有内容已经送达。"
        }
        "If a password is missing: a key of `ssh` needs `ssh-add` first. For any other address, have a credential helper keep it, or run `GIT_TERMINAL_PROMPT=1 herdr-scrum push` in a terminal to have Git ask for it" => {
            "如果是缺少密码：`ssh` 的密钥需要先运行 `ssh-add`；其他地址请让凭据助手保存密码，\
             或在终端里运行 `GIT_TERMINAL_PROMPT=1 herdr-scrum push`，让 Git 来问"
        }
        "{} items · {} archived" => "{} 项 · {} 项已归档",
        "WIP over: {}" => "超过 WIP 上限：{}",
        "In Progress has {} item(s); the WIP limit is {}" => {
            "“进行中”有 {} 个工作项；WIP 上限是 {}"
        }
        "In Progress has {} item(s), including those still starting; the WIP limit is {}" => {
            "“进行中”有 {} 个工作项，其中有的还在启动；WIP 上限是 {}"
        }
        "In Progress has {} item(s) on {}; the WIP limit there is {}" => {
            "“进行中”有 {} 个工作项在 {} 上；那里的 WIP 上限是 {}"
        }
        "{} has {} item(s) In Progress or on their way; the WIP limit there is {}" => {
            "{} 上有 {} 个工作项在进行中或已派出；那里的 WIP 上限是 {}"
        }
        "Review has {} item(s); the WIP limit is {}" => "“评审”有 {} 个工作项；WIP 上限是 {}",
        "config: {}; keeping the previous config; dispatch paused" => {
            "配置：{}；沿用之前的配置；派发已暂停"
        }
        "config.toml, line {}: {}; keeping the previous config; dispatch paused" => {
            "config.toml 第 {} 行：{}；沿用之前的配置；派发已暂停"
        }
        "there is no setting `{}`" => "没有 `{}` 这个设置",
        "`[{}]` has no setting `{}`" => "`[{}]` 里没有 `{}` 这个设置",
        "`[{}]` has no setting `{}`; move it above the first `[...]`" => {
            "`[{}]` 里没有 `{}` 这个设置，请把它移到第一个 `[...]` 之前"
        }
        "`[extra_agent_args]` has no setting `{}`; write a section `[extra_agent_args.{}]` with \
         `easy`, `medium`, `hard`, `review` or `finalize`" => {
            "`[extra_agent_args]` 里没有 `{}` 这个设置；请写成 `[extra_agent_args.{}]` 小节，\
             里面可以写 `easy`、`medium`、`hard`、`review` 或 `finalize`"
        }
        "`[keys] {} = {}` has no effect: a key is a single character" => {
            "`[keys] {} = {}` 不生效：按键只能是一个字符"
        }
        "`[keys] {} = {}` has no effect: this is the key of `{}`" => {
            "`[keys] {} = {}` 不生效：这是 `{}` 的按键"
        }
        "check config.toml: {}" => "请检查 config.toml：{}",
        "press {} to correct it" => "按 {} 修改",
        "edit the config: {}" => "修改配置：{}",
        "config read again" => "已重新读取配置",
        "config unchanged" => "配置没有改动",
        "reopen the board to apply: {}" => "重新打开看板后才生效：{}",
        "agent sync: {}" => "同步 Agent：{}",
        "agents: {}" => "读取 Agent：{}",
        "Automatic Review: {}" => "自动审核：{}",
        // Warnings after a move, a Rework or an acceptance
        "{} worktree has uncommitted changes ({}); commit them before Review so the reviewer diff and finalize merge include them" => {
            "{} 的 worktree 里有未提交的改动（{}）；请在移到“评审”前提交，这样审核者的改动和收尾合并才会包含它们"
        }
        "{} is not ready: {}" => "{} 未就绪：{}",
        "{} is not ready: {} (Definition of Ready bypassed with --force)" => {
            "{} 未就绪：{}（已用 --force 跳过就绪定义）"
        }
        "{}: Definition of Done gate bypassed with --force (recorded)" => {
            "{}：已用 --force 跳过完成定义校验（已记录）"
        }
        "{}: Definition of Done checks skipped; the board has no repository checkout" => {
            "{}：已跳过完成定义校验；看板没有仓库检出目录"
        }
        "{}: Definition of Done checks skipped; all commits of its branch are in {} already" => {
            "{}：已跳过完成定义校验；它的分支的提交都已经在 {} 里"
        }
        "the checkout got another commit while the DoD checks ran, so their results do not count; run `item check {}` again" => {
            "校验运行期间检出目录多了一个提交，所以这些结果不算数；请再运行一次 `item check {}`"
        }
        "{} does not meet the Definition of Done:\n  - {}" => {
            "{} 不满足完成定义：\n  - {}"
        }
        "{}: Automatic Review did not start: {}" => {
            "{}：自动审核没有启动：{}"
        }
        "{}: Automatic Review: {}" => "{}：自动审核：{}",
        "notifications: {}" => "通知：{}",
        "notification: {}" => "通知失败：{}",
        "Merge Queue: {}" => "合并队列：{}",
        "Start Queue: {}" => "启动队列：{}",
        "worktree mode needs a Git repository; {} is not one, so {} mode is used" => {
            "worktree 模式需要 Git 仓库；{} 不是 Git 仓库，所以改用 `{}` 模式"
        }
        "there is other work on {}, which its agent does not begin with; it is kept at {}" => {
            "{} 上还有别的工作，它的 Agent 不会带着这些工作开始；这些工作保存在 {}"
        }
        "not copied, because Git does not ignore them in {}: {}" => {
            "没有复制，因为 Git 在 {} 里不忽略它们：{}"
        }
        "there is other work on {}, which stays on this computer; it is kept at {}" => {
            "{} 上还有别的工作，它留在这台电脑上；保存在 {}"
        }
        "the hub does not have it yet: {}; the background timer tries again every minute" => {
            "同步服务还没有收到它：{}；后台定时器每分钟会再试一次"
        }
        "nothing on this computer listens for the answer, so the item stays Ready until `herdr-scrum watch install` has set that up" => {
            "这台电脑上没有监听回答的进程，所以工作项会停在“就绪”，直到用 `herdr-scrum watch install` 设置好"
        }
        "nothing on this computer listens to the hub, so what waits for another machine is not started until `herdr-scrum watch install` has set that up" => {
            "这台电脑上没有监听同步服务的进程，所以等待其它机器的工作项不会启动，直到用 `herdr-scrum watch install` 设置好"
        }
        "the uncommitted changes in {} had gone to the other machine, so what has come back takes their place; they are kept at {}" => {
            "{} 里未提交的改动已经去了另一台机器，所以回来的工作取代了它们；那些改动保存在 {}"
        }
        "{} was at {}, which is not part of the work that has arrived" => {
            "{} 原来在 {}，那个提交不属于已经到达的工作"
        }
        "--criteria-json ignored: {} has no acceptance criteria" => {
            "--criteria-json 已忽略：{} 没有验收标准"
        }
        "--dod-json ignored: no Definition of Done is configured ({} bytes)" => {
            "--dod-json 已忽略：没有配置完成定义（{} 字节）"
        }
        "an approval must report every Definition of Done entry with --dod-json; missing: {}" => {
            "通过审核时必须用 --dod-json 报告每一项完成定义；缺少：{}"
        }
        "the review approves an item whose Definition of Done is unmet: {}" => {
            "这次审核通过的工作项有未满足的完成定义：{}"
        }
        "{} is Blocked: its agent is Waiting for Approval" => {
            "{} 已阻塞：它的 Agent 正在等待你确认"
        }
        "{} is Blocked: its agent on {} is Waiting for Approval" => {
            "{} 已阻塞：它在 {} 上的 Agent 正在等待你确认"
        }
        "{} is in Review again: its agent has exited" => {
            "{} 又回到了“评审”：它的 Agent 已退出"
        }
        "{} is in Review again: its agent on {} has exited" => {
            "{} 又回到了“评审”：它在 {} 上的 Agent 已退出"
        }
        "cannot tell whether the agent of {} is working: {}; if it is, run `sync` before it stops, or the board will miss that" => {
            "无法判断 {} 的 Agent 是否正在工作：{}；如果它正在工作，请在它停下前运行 `sync`，否则看板会错过"
        }
        "timebox: {}" => "时间盒：{}",
        "product goal: {}" => "产品目标：{}",
        "sprints: {}" => "冲刺列表：{}",
        "items: {}" => "工作项：{}",
        "blocked reasons: {}" => "阻塞原因：{}",
        "reworks: {}" => "退回记录：{}",
        "reviews: {}" => "审核：{}",
        "finalizes: {}" => "收尾：{}",
        "start queue: {}" => "启动队列：{}",
        "check rounds: {}" => "校验：{}",
        "cycle times: {}" => "周期时间：{}",
        "your turn: {}" => "轮到你：{}",
        "boards: {}" => "看板：{}",
        "completion reports: {}" => "完工报告：{}",
        "round cleanup: {}" => "清理已结束的审核、收尾和校验：{}",
        "dependencies: {}" => "依赖：{}",
        "assign: {}" => "分配：{}",
        "{} is assigned to {}" => "{} 已分配给 {}",
        "{} is not assigned to a machine any more" => "{} 已取消分配",
        "{} item(s) assigned to {}" => "已把 {} 项分配给 {}",
        "{} item(s) are not assigned to a machine any more" => "已取消 {} 项的分配",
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
        "the DoD checks of {} are waiting for their turn; accept it once they are done" => {
            "{} 的完成定义校验还在排队；请等它们结束后再接受"
        }
        "the agent of {} is in the Herdr session {}; go on there" => {
            "{} 的 Agent 在 Herdr 会话 {} 里；请到那里操作"
        }
        "the agent of {} is gone: its Herdr session {} has ended; {}" => {
            "{} 的 Agent 已经不在：它所在的 Herdr 会话 {} 已结束；{}"
        }
        "{} returns the item to a new one" => "按 {} 把工作项退回给新的 Agent",
        "{} starts a new one" => "按 {} 启动新的 Agent",
        "move it to Ready ({}), then {} starts a new one" => {
            "请先把它移到“就绪”（{}），再按 {} 启动新的 Agent"
        }
        "unblock it ({}) and move it to Ready ({}), then {} starts a new one" => {
            "请先解除阻塞（{}）并移到“就绪”（{}），再按 {} 启动新的 Agent"
        }
        "{} links it to one here" => "按 {} 关联当前会话里的 Agent",
        "{} is being reviewed by {}; wait for the verdict, or press {} to cancel the review" => {
            "{} 正由审核者 {} 审核；请等待结论，或按 {} 取消审核"
        }
        "{} is being merged by {}; wait for the result, or press {} to cancel the merge" => {
            "{} 正由收尾 Agent {} 合并；请等待结果，或按 {} 取消合并"
        }
        "{} is being reviewed already; wait for the verdict, \
         or press {} to cancel the review" => {
            "{} 已经在审核；请等待结论，或按 {} 取消审核"
        }
        "{} is accepted already and waits to be merged; \
         press {} to take it out of the queue" => {
            "{} 已被接受，正在排队等待合并；按 {} 可以取消排队"
        }
        "{} is in the start queue already; press {} to take it out of the queue" => {
            "{} 已经在启动队列里；按 {} 可以取消排队"
        }
        "another process is starting the agent of {}; press {} to cancel that" => {
            "另一个进程正在启动 {} 的 Agent；按 {} 可以取消"
        }
        "{} is not in the start queue any more" => "{} 已经不在启动队列里",
        "{} is assigned to the machine {}, so it cannot be started here; \
         press {} to cancel the assignment" => {
            "{} 已分配给机器 {}，不能在这里启动；按 {} 可以取消分配"
        }
        "{} is linked to {} on this computer; unlink it first ({})" => {
            "{} 在这台电脑上关联了 {}；请先解除关联（按 {}）"
        }
        // Dispatching items to other Machines.
        "dispatching" => "派发中",
        "Dispatch" => "派发",
        "saved progress: {}" => "存下的进度：{}",
        "Saved Progress" => "存下的进度",
        "progress" => "进度",
        "saved as of {}, with what was not committed" => "已存到 {}，包括没有提交的改动",
        "saved as of {}; what was not committed is only on {}" => {
            "已存到 {}；没有提交的改动只在 {} 上"
        }
        "saved as of {}; everything was committed" => "已存到 {}；当时全部都已提交",
        "nothing new since the last report" => "上次报告之后没有新的",
        "nothing saved so far" => "还没有存下的进度",
        "{} was asked for the rest" => "已请 {} 把其余的送来",
        "{}; {}" => "{}；{}",
        "dispatches: {}" => "派发：{}",
        "dispatching {} to {}…" => "正在把 {} 派发给 {}…",
        "dispatched to {}: {}" => "已派发给 {}：{}",
        "starts now on {}" => "马上在 {} 上启动",
        "starts now on {}, on branch {} from {} at {}" => {
            "马上在 {} 上启动，分支 {}，从 {} 的 {} 开始"
        }
        "starting on {} · {}" => "正在 {} 上启动 · 已 {}",
        // Those that wait in the Start Queue for their Machine.
        "queued to start on {} · waits for {}" => "排队等待在 {} 上启动 · 等 {}",
        "queued to start on {} · waits until it is online" => "排队等待在 {} 上启动 · 等它上线",
        "queued to start on {} · next once it has room" => {
            "排队等待在 {} 上启动 · 有空位就轮到它"
        }
        "queued to start on {} · waits for room there, {} ahead" => {
            "排队等待在 {} 上启动 · 等那里有空位，前面 {} 项"
        }
        "queued to start on {} · waits until it is back" => {
            "排队等待在 {} 上启动 · 它已离开，等它回来"
        }
        "already queued for {} · waits until it is back" => {
            "已经在排队，去 {} · 它已离开，等它回来"
        }
        "waits until {} is back" => "{} 已离开，等它回来",
        "queued to start · waits for the last work from {}" => {
            "排队等待启动 · 等 {} 传来最后的进度"
        }
        "already queued · waits for the last work from {}" => {
            "已经在排队 · 等 {} 传来最后的进度"
        }
        "waits for the last work from {}" => "等 {} 传来最后的进度",
        "already queued for {} · waits for {}" => "已经在排队，去 {} · 等 {}",
        "already queued for {} · waits until it is online" => "已经在排队，去 {} · 等它上线",
        "already queued for {} · next once it has room" => {
            "已经在排队，去 {} · 有空位就轮到它"
        }
        "already queued for {} · waits for room there, {} ahead" => {
            "已经在排队，去 {} · 等那里有空位，前面 {} 项"
        }
        // Those that the Start Queue chooses a Machine for.
        "{}, chosen by the queue" => "{}（由队列选）",
        "chosen by the queue, now {}" => "由队列选，现在会选 {}",
        "chosen by the queue" => "由队列选",
        "any → {}" => "由队列选 → {}",
        "any machine" => "由队列选",
        "queued to start · goes to {} next" => "排队等待启动 · 接下来去 {}",
        "queued to start · next once a machine has room" => {
            "排队等待启动 · 有机器空出位置就轮到它"
        }
        "queued to start · waits until a machine has room, {} ahead" => {
            "排队等待启动 · 等机器有空位，前面 {} 项"
        }
        "queued to start · waits until a machine is online" => "排队等待启动 · 等机器上线",
        "queued to start · no machine takes it" => "排队等待启动 · 没有机器接受它",
        "queued to start · waits for a machine" => "排队等待启动 · 等机器",
        "already queued · goes to {} next" => "已经在排队 · 接下来去 {}",
        "already queued · next once a machine has room" => {
            "已经在排队 · 有机器空出位置就轮到它"
        }
        "already queued · waits until a machine has room, {} ahead" => {
            "已经在排队 · 等机器有空位，前面 {} 项"
        }
        "already queued · waits until a machine is online" => "已经在排队 · 等机器上线",
        "already queued · no machine takes it" => "已经在排队 · 没有机器接受它",
        "already queued · waits for a machine" => "已经在排队 · 等机器",
        "goes to {} next" => "接下来去 {}",
        "waits until a machine has room" => "等机器有空位",
        "waits until a machine has room, {} ahead" => "等机器有空位，前面 {} 项",
        "waits until a machine is online" | "once one is online" => "等机器上线",
        "no machine takes it" => "没有机器接受它",
        "no machine to choose" => "没有可选的机器",
        "waits for a machine" => "等机器",
        "for a machine that the queue chooses" => "由队列选机器",
        "the start queue chose {}" => "由队列选定 {}",
        "started on {}" => "在 {} 上开始",
        "Its agent starts by itself once every dependency is Done and a machine that gets new \
         items is online and has room. The queue chooses that machine." => {
            "所有依赖完成，而且接新工作项、能接受这一项的机器在线、有空位以后，Agent 会自动启动。机器由队列选。"
        }
        "for {}, waits for {}" => "去 {}，等 {}",
        "waits until {} is online" => "等 {} 上线",
        "waits until {} has room" => "等 {} 有空位",
        "waits until {} has room, {} ahead" => "等 {} 有空位，前面 {} 项",
        "dispatched to {}" => "已派发给 {}",
        "once {} is online" => "等 {} 上线",
        "next on {}" => "{} 有空位就启动",
        "on {} · {} ahead" => "排在 {} 上 · 前面 {} 项",
        "Starting on another machine" => "正在另一台机器上启动",
        "The start is over" => "启动已经结束",
        "its agent works on {}" => "Agent 已在 {} 上工作",
        "starting on {}" => "正在 {} 上启动",
        "not on its way to {} any more" => "不再派发给 {}",
        "Its agent starts by itself once every dependency is Done, and {} is online and has room." => {
            "所有依赖完成，并且 {} 在线、有空位以后，Agent 会自动启动。"
        }
        "If you cancel it, the item stays Ready and assigned to {}. You can start or queue it again." => {
            "取消后，工作项留在“就绪”，仍然分配给 {}。你可以再次启动或排队。"
        }
        "{}: start cancelled; it stays Ready and assigned to {}" => {
            "已取消 {} 的启动；它留在“就绪”，仍然分配给 {}"
        }
        "{}: nothing was cancelled ({})" => "{} 没有可以取消的（{}）",
        "for {}" => "去 {}",
        "the hub does not know {} any more" => "同步服务上已经没有 {}",
        "the board is not shared with {} any more" => "这块看板已经不再和 {} 共享",
        "{} gets no new items: `[machines.{}] assign = false` in config.toml" => {
            "不给 {} 分配新的工作项：配置里写了 `[machines.{}] assign = false`"
        }
        "{} has been away for {} and gets no new items; press Ctrl-O on it to say that it is \
         back" => "{} 已离开 {}，不给它分配新的工作项；在它上面按 Ctrl-O 表示它回来了",
        "{} cannot be started on {}, which has been away for {}; press {} to choose another \
         machine, or Ctrl-O there to say that it is back" => {
            "{} 不能在 {} 上启动：这台机器已离开 {}；按 {} 可以换一台机器，在那里按 Ctrl-O \
             表示它回来了"
        }
        "{} cannot be started on {}, which gets no new items: \
         `[machines.{}] assign = false` in config.toml; press {} to choose another machine" => {
            "{} 不能在 {} 上启动，不给它分配新的工作项：配置里写了 `[machines.{}] \
             assign = false`；按 {} 可以换一台机器"
        }
        "{} is {}, and {} only takes items up to {}: \
         `[machines.{}] max_difficulty = \"{}\"` in config.toml; \
         change the difficulty of the item or this setting, or choose another machine" => {
            "{} 的难度是{}，超过了 {} 的难度上限（{}）：配置里写了 `[machines.{}] \
             max_difficulty = \"{}\"`；可以改工作项的难度或这项设置，也可以换一台机器"
        }
        "{} is {} now, and {} only takes items up to {}: \
         `[machines.{}] max_difficulty = \"{}\"` in config.toml; it cannot be started there unless you \
         change its difficulty or this setting, or assign it to another machine" => {
            "{} 的难度现在是{}，超过了 {} 的难度上限（{}）：配置里写了 `[machines.{}] \
             max_difficulty = \"{}\"`；它不能在那里启动，除非改它的难度或这项设置，或者换一台机器"
        }
        "{} already has {} points on the board; the {} points in the plan do not take effect" => {
            "{} 在看板上已有 {} 点；计划里的 {} 点不会生效"
        }
        "{} has no points on the board; the {} points in the plan do not take effect" => {
            "{} 在看板上没有点数；计划里的 {} 点不会生效"
        }
        "{} cannot be queued: it is {}, and no machine of the board takes such items, see \
         `[machines.NAME] max_difficulty` in config.toml; change the difficulty of the item or \
         such a setting" => {
            "{} 不能排队：它的难度是{}，这块看板的机器都不接受这样的工作项，见配置里的 \
             `[machines.NAME] max_difficulty`；可以改工作项的难度或这项设置"
        }
        // Why an item has left the Start Queue.
        "{} takes no hard items: `[machines.{}] max_difficulty = \"{}\"` in config.toml" => {
            "{} 不接受困难的工作项：配置里写了 `[machines.{}] max_difficulty = \"{}\"`"
        }
        "{} takes no medium items: `[machines.{}] max_difficulty = \"{}\"` in config.toml" => {
            "{} 不接受中等难度的工作项：配置里写了 `[machines.{}] max_difficulty = \"{}\"`"
        }
        "{} takes no medium items, which this one is by default: \
         `[machines.{}] max_difficulty = \"{}\"` in config.toml" => {
            "{} 不接受中等难度的工作项，这一项没有标明难度，按中等看待：配置里写了 \
             `[machines.{}] max_difficulty = \"{}\"`"
        }
        "no machine of the board takes hard items, see `[machines.NAME] max_difficulty` in \
         config.toml" => {
            "这块看板的机器都不接受困难的工作项，见配置里的 `[machines.NAME] max_difficulty`"
        }
        "no machine of the board takes medium items, see `[machines.NAME] max_difficulty` in \
         config.toml" => {
            "这块看板的机器都不接受中等难度的工作项，见配置里的 `[machines.NAME] max_difficulty`"
        }
        "no machine of the board takes medium items, which this one is by default, see \
         `[machines.NAME] max_difficulty` in config.toml" => {
            "这块看板的机器都不接受中等难度的工作项，这一项没有标明难度，按中等看待，见配置里的 \
             `[machines.NAME] max_difficulty`"
        }
        "{} cannot be queued: no machine gets new items that has joined the board, see \
         `[machines.NAME] assign` in config.toml" => {
            "{} 不能排队：加入了看板的机器都不分配新的工作项，见配置里的 `[machines.NAME] assign`"
        }
        "{} cannot be started on {}, which has been offline for {}" => {
            "{} 不能在 {} 上启动：这台机器已离线 {}"
        }
        "{} cannot be started on {}: nobody has used its connection code yet" => {
            "{} 不能在 {} 上启动：它的连接码还没有人用过"
        }
        "{} cannot be started on {}, which has not joined this board; \
         run `herdr-scrum boards join` there" => {
            "{} 不能在 {} 上启动：它还没有加入这块看板；请在那台机器上运行 `herdr-scrum boards join`"
        }
        "{} is assigned to the machine {}, but its board is not shared; \
         run `herdr-scrum boards share` first, or press {} to cancel the assignment" => {
            "{} 已分配给机器 {}，但看板还没有共享；\
             请先运行 `herdr-scrum boards share`，或按 {} 取消分配"
        }
        // Their notes in the history.
        "to {} from {} at {}, with the earlier work up to {} and its uncommitted changes" => {
            "派发给 {}，从 {} 的 {} 开始，带上到 {} 为止的已有进度和没有提交的改动"
        }
        "to {} from {} at {}, with the earlier work up to {}" => {
            "派发给 {}，从 {} 的 {} 开始，带上到 {} 为止的已有进度"
        }
        "what was only on this computer is kept at {}" => "只有这台电脑才有的内容保存在 {}",
        "{} goes on with the commits on {}" => "{} 接着 {} 上的提交做",
        "{} goes on with the uncommitted changes on {}" => "{} 接着 {} 上没有提交的改动做",
        "{} goes on with the commits and the uncommitted changes on {}" => {
            "{} 接着 {} 上的提交和没有提交的改动做"
        }
        "to {} from {} at {}" => "派发给 {}，从 {} 的 {} 开始",
        "to {} once more, with the commits that it lacked" => "补上缺的提交，再次派发给 {}",
        "{} on {}" => "{}，在 {} 上",
        "on {}: {}" => "在 {} 上：{}",
        "{} did not pick it up within two minutes" => "{} 两分钟内没有取走",
        "it could not be sent to {} in time" => "没能及时发给 {}",
        "{} has left the board" => "{} 已退出这块看板",
        "{} still lacks commits after it got them once more" => "补发之后，{} 仍然缺提交",
        "the commits that {} lacks could not be packed: {}" => "{} 缺的提交没能打包：{}",
        "{} does not understand it; update `herdr-scrum` there" => {
            "{} 不认识这条派发；请更新那台机器上的 `herdr-scrum`"
        }
        "{} has been dispatched to {}" => "{} 已派发给机器 {}",
        "{} has been dispatched to {}, where its agent has not started yet" => {
            "{} 已派发给机器 {}，那里的 Agent 还没有启动"
        }
        "{} is not worked on at {} any more: its dispatch is over" => {
            "{} 已经不在机器 {} 上做：它的派发已经结束"
        }
        "the code of {} is still on {}; its commits come here with the Completion Report" => {
            "{} 的代码还在机器 {} 上；报告完工时，提交才会送到这里"
        }
        "the board of {} is not shared with other machines" => {
            "{} 所在的看板没有共享给其他机器"
        }
        "the agent of {} is on {}; run `herdr agent focus {}` there" => {
            "{} 的 Agent 在机器 {} 上；请到那里运行 `herdr agent focus {}`"
        }
        "the agent of {} is on {}" => "{} 的 Agent 在机器 {} 上",
        // Asking that machine to show it.
        "asking {} to show the agent of {}…" => "正在请机器 {} 跳到 {} 的 Agent…",
        "{} shows the agent of {} now; select that machine in the sidebar of Herdr" => {
            "机器 {} 已经跳到 {} 的 Agent；请在 Herdr 的侧边栏选择这台机器"
        }
        "the agent of {} is on {}, which has been offline for {}" => {
            "{} 的 Agent 在机器 {} 上，它已离线 {}"
        }
        "the agent of {} is on {}, which is offline" => "{} 的 Agent 在机器 {} 上，它已离线",
        "the agent of {} is on {}; {}, which has to pass that on, has been offline for {}" => {
            "{} 的 Agent 在机器 {} 上；要由主机 {} 转告，它已离线 {}"
        }
        "the agent of {} is on {}; the hub could not be reached in time to ask for it" => {
            "{} 的 Agent 在机器 {} 上；没能及时联系上同步服务，所以没有跳"
        }
        "the agent of {} is on {}; {} has no live connection and did not notice in time, so \
         nothing has moved" => {
            "{} 的 Agent 在机器 {} 上；机器 {} 没有实时连接，没能及时收到，所以没有跳"
        }
        "the agent of {} is on {}; {} did not react in time, so nothing has moved" => {
            "{} 的 Agent 在机器 {} 上；机器 {} 没有及时反应，所以没有跳"
        }
        "the agent of {} is on {}; no answer came from {}, where the focus may have moved" => {
            "{} 的 Agent 在机器 {} 上；没有收到机器 {} 的回答，焦点可能已经移动"
        }
        "the agent of {} is on {}; the hub does not ask {} for it: {}" => {
            "{} 的 Agent 在机器 {} 上；同步服务没有转给机器 {}：{}"
        }
        "the agent of {} is on {}; update herdr-scrum on {}, which is too old to pass that on" => {
            "{} 的 Agent 在机器 {} 上；请更新主机 {} 上的 `herdr-scrum`，它太旧，不能转告"
        }
        "the agent of {} is on {}; update herdr-scrum there, or run `herdr agent focus {}` there" => {
            "{} 的 Agent 在机器 {} 上；请更新那里的 `herdr-scrum`，或到那里运行 `herdr agent focus {}`"
        }
        "the agent of {} is on {}; update herdr-scrum there to get to it from here" => {
            "{} 的 Agent 在机器 {} 上；更新那里的 `herdr-scrum` 以后才能从这里跳过去"
        }
        "the agent of {} is on {}, where Herdr is not running" => {
            "{} 的 Agent 在机器 {} 上，那里没有打开的 Herdr 会话"
        }
        "the agent of {} on {} has exited" => "{} 在机器 {} 上的 Agent 已经退出",
        "the agent of {} on {} has not started yet" => "{} 在机器 {} 上的 Agent 还没有启动",
        "nobody works on {} any more" => "{} 已经没有 Agent 在做",
        "{} could not show the agent of {}: {}" => "机器 {} 没能跳到 {} 的 Agent：{}",
        "sent to {}, where the agent of {} works" => {
            "已发给机器 {}，{} 的 Agent 在那里工作"
        }
        "sent to {}, which has been offline for {}; the agent of {} gets it once that machine \
         is back" => {
            "已发给机器 {}，它已离线 {}；恢复以后才会送到 {} 的 Agent"
        }
        "kept for {}, where the agent of {} works; this computer has not heard from the hub \
         lately, and sends it once it does" => {
            "已为机器 {} 留下，{} 的 Agent 在那里工作；这台电脑最近联系不上同步服务，\
             联系上以后才会发出"
        }
        "not delivered by {}, the agent is Waiting for Approval: {}" => {
            "机器 {} 没能送到，Agent 正在等待你确认：{}"
        }
        "not delivered by {}, the agent has exited: {}" => {
            "机器 {} 没能送到，Agent 已经退出：{}"
        }
        "not delivered by {}, the Herdr session does not run: {}" => {
            "机器 {} 没能送到，那里的 Herdr 会话没有运行：{}"
        }
        "maybe not delivered by {}, which was interrupted: {}" => {
            "机器 {} 送的时候被中断，不确定是否送到：{}"
        }
        "not delivered by {} ({}): {}" => "机器 {} 没能送到（{}）：{}",
        // Taking them back.
        "{} has been dispatched to {}; take it back first (select it and press {})" => {
            "{} 已派发给机器 {}；请先收回（选中它并按 {}）"
        }
        "{} is not at another machine" => "{} 不在别的机器上",
        "{} is not at another machine any more." => "{} 已经不在别的机器上了。",
        "Take back" => "收回",
        "Take back {} from {}?" => "收回 {}（现在在 {} 上）？",
        "take back: {}" => "收回：{}",
        "{} stays where it is" => "{} 留在原处",
        "{} is taken back from {}; it is Ready now" => "已收回 {}（原来在 {} 上）；它回到了“就绪”",
        "{} is online, and the agent there is about to start." => "{} 在线，那里的 Agent 即将启动。",
        "{} is online, and the agent there is at work." => "{} 在线，那里的 Agent 正在工作。",
        "{} is online, and the agent there is blocked." => "{} 在线，那里的 Agent 被阻塞了。",
        "{} is online, and the agent there has ended its work." => {
            "{} 在线，那里的 Agent 已结束工作。"
        }
        "{} has been offline for {}. Whether the agent there is still at work is unknown." => {
            "{} 已离线 {}，不知道那里的 Agent 是否还在工作。"
        }
        "Whether {} is online and the agent there is still at work is unknown." => {
            "不知道 {} 是否在线，也不知道那里的 Agent 是否还在工作。"
        }
        "The agent is stopped. Its worktree and its branch stay on {}." => {
            "Agent 会停下，它的 worktree 和分支留在 {} 上。"
        }
        "Once {} hears of this, it stops the agent. The worktree and the branch stay there. What the agent reports until then has no effect any more." => {
            "{} 得知后会停下 Agent，worktree 和分支留在那里。在那之前，Agent 的报告不再起作用。"
        }
        "What the agent had done by {} is on this computer, with what was not committed then." => {
            "Agent 到 {} 为止做的已经存在这台电脑上，包括当时没有提交的改动。"
        }
        "What the agent had committed by {} is on this computer. What was not committed was too large to send, so it is only on {}." => {
            "Agent 到 {} 为止的提交已经存在这台电脑上。没有提交的改动太大，没有送来，只在 {} 上。"
        }
        "What the agent had done by {} is on this computer. All of it was committed." => {
            "Agent 到 {} 为止做的已经存在这台电脑上，当时全部都已提交。"
        }
        "What was reported is on this computer. Nothing has come since." => {
            "报告过的提交这台电脑上都有，之后没有再送来新的。"
        }
        "Nothing of what the agent has done is saved on this computer so far." => {
            "Agent 做的还没有存到这台电脑上。"
        }
        "{} is asked for what is missing here when the agent is stopped. That also stays there, on the branch {}." => {
            "Agent 停下时，会请 {} 把这里还缺的送来；那些也留在那里的分支 {} 上。"
        }
        "What is missing here stays on {}, on the branch {}." => {
            "这里还缺的留在 {} 的分支 {} 上。"
        }
        "{} goes back to Ready. It can then be started here or on another machine." => {
            "{} 回到“就绪”，之后可以在这台电脑或别的机器上启动。"
        }
        "{} leaves Review for Ready. If its result is good, accept it instead." => {
            "{} 会离开“评审”，回到“就绪”。如果结果没有问题，请改为接受它。"
        }
        "{} came from the main machine of its board, which accepts and merges it" => {
            "{} 是主机派发到这台电脑的，由主机接受并合并"
        }
        "no machine named {} is registered with the hub; there are: {}" => {
            "同步服务上没有登记名为 {} 的机器；已登记的有：{}"
        }
        "the start of {} was cancelled while its agent started" => {
            "{} 的启动在 Agent 启动期间被取消"
        }
        "another worktree is still being created; start the item again later: {}" => {
            "另一个 worktree 还在创建；请稍后重新启动这个工作项：{}"
        }
        "{} is being merged already; wait for the result, \
         or press {} to cancel the merge" => {
            "{} 已经在合并；请等待结果，或按 {} 取消合并"
        }
        "{} cannot be reviewed by the agent that implements it" => "{} 不能由实现它的 Agent 审核",
        "{} cannot be reviewed by its own implementing agent {}" => {
            "{} 不能由实现它的 Agent {} 审核"
        }
        "{} is {}; only an item in Review can be returned for Rework" => {
            "{} 处于“{}”状态；只有“评审”状态的工作项可以退回返工"
        }
        "{} is {}; move it to Ready before starting" => {
            "{} 处于“{}”状态；请先把它移到“就绪”，再启动"
        }
        "the item is {} now; only Ready items can be started" => {
            "工作项现在处于“{}”状态；只有“就绪”状态的工作项可以启动"
        }
        "the item is {} now; only Review items can be reviewed or accepted" => {
            "工作项现在处于“{}”状态；只有“评审”状态的工作项可以审核或接受"
        }
        "the item is {} now and cannot go to {}" => "工作项现在处于“{}”状态，不能移到“{}”",
        "item not found: {}" => "找不到工作项 {}",
        "{} is already linked to agent {} (pane {}); unlink it first ({})" => {
            "{} 已关联 Agent {}（窗格 {}），它还在运行；请先解除关联（按 {}）"
        }
        "{} stays in Review: {} is Waiting for Approval; \
         answer it first ({}), then return the item again" => {
            "{} 留在“评审”：{} 正在等待你确认；请先回答它（按 {}），再重新退回工作项"
        }
        "{} stays in Review: cannot tell whether its agent is still running: {}" => {
            "{} 留在“评审”：无法判断它的 Agent 是否还在运行：{}"
        }
        "{}'s linked agent {} is not running; nothing was sent" => {
            "{} 关联的 Agent {} 没有在运行；什么也没有发出"
        }
        "{}'s linked agent {} is not running; {} is another agent, so nothing was sent to it" => {
            "{} 关联的 Agent {} 没有在运行；{} 是另一个 Agent，所以没有发给它"
        }
        "cannot find a free agent name (tried {}, {}-2..{}-20)" => {
            "找不到可用的 Agent 名称（已试过 {}、{}-2 到 {}-20）"
        }
        "the review of {} was cancelled while its reviewer started" => {
            "{} 的审核在审核者启动期间被取消"
        }
        "the merge of {} was cancelled while its finalizer started" => {
            "{} 的合并在收尾 Agent 启动期间被取消"
        }
        "another start is preparing the worktree now: {}" => {
            "另一次启动正在准备这个 worktree：{}"
        }
        "the worktree of {} has uncommitted changes; commit or remove them first: {}" => {
            "{} 的 worktree 里有未提交的改动；请先提交或删除：{}"
        }
        "board {} has no repo_root; open it from a repository" => {
            "看板 {} 没有仓库根目录（repo_root）；请在仓库里打开它"
        }
        "repository path does not exist: {}" => "仓库路径不存在：{}",
        "worktree mode needs a Git repository; use a Git-backed board, \
         or set workspace_mode = \"shared\" or \"per-item\"; this is not one: {}" => {
            "worktree 模式需要 Git 仓库；请改用 Git 仓库的看板，\
             或设置 workspace_mode = \"shared\" 或 \"per-item\"；这里不是 Git 仓库：{}"
        }
        "{} cannot be checked: its branch has no worktree here; open it again with `{}`" => {
            "无法校验 {}：它的分支在这里没有 worktree；用这条命令开回来：`{}`"
        }
        "{}: its worktree is on another branch or a detached HEAD; switch back to the item's \
         branch in it with `{}`" => {
            "{}：它的 worktree 在别的分支或没有检出分支的状态；请在它的目录里用这条命令切回工作项的分支：`{}`"
        }
        "{}: its worktree {} is locked ({}), so its registration stays; unlock it with `{}` if \
         the directory is gone" => {
            "{} 的 worktree {} 被锁住了（{}），所以没有清除它的登记；如果目录确实已经不在，用这条命令解锁：`{}`"
        }
        "{}: its worktree {} is locked, so its registration stays; unlock it with `{}` if the \
         directory is gone" => {
            "{} 的 worktree {} 被锁住了，所以没有清除它的登记；如果目录确实已经不在，用这条命令解锁：`{}`"
        }
        "{}: the directory of its worktree {} was deleted; the worktree was created again at \
         the same place, and uncommitted changes that were in it are gone" => {
            "{}：它的 worktree 目录 {} 被删除了；已在原位置重新开出 worktree，其中没有提交的改动已经没有了"
        }
        "{} is not merged: {} has commits that {} lacks, and no worktree is on that branch to \
         merge them from; bring it back with `{}`, then accept the item again" => {
            "{} 还没有合并：{} 有 {} 没有的提交，但没有 worktree 在这个分支上，无法合并；\
             用这条命令恢复它，再重新接受该工作项：`{}`"
        }
        "{} is not merged: {} has commits that {} lacks, and is checked out in {}, which the \
         board has not created and leaves as it is; get the branch back into the worktree of the \
         item with `{}`, then accept the item again" => {
            "{} 还没有合并：{} 有 {} 没有的提交，但它检出在 {}，那里不是看板建的 worktree，\
             看板不会动它；用这条命令把分支换回工作项的 worktree，再重新接受该工作项：`{}`"
        }
        "{} is not merged: {} has commits that {} lacks, but the board has no record of starting \
         the item, so it does not know whose work that is and neither merges nor removes it; merge \
         it yourself with `{}`, then accept the item again" => {
            "{} 还没有合并：{} 有 {} 没有的提交，但看板没有启动过该工作项的记录，不知道这是谁的内容，\
             不会合并也不会删除；请用这条命令自行合并，再重新接受该工作项：`{}`"
        }
        "{}: its branch {} is checked out in {}, which the board has not created and does not work \
         in; take the branch out of there with `{}`, then try again" => {
            "{}：它的分支 {} 检出在 {}，那里不是看板建的 worktree，看板不会在里面工作；\
             用这条命令把分支移出来，再试一次：`{}`"
        }
        "the base branch of {} is not known: {} is its own branch, and the main checkout is on \
         that; switch the main checkout to the base branch, or set `[worktree] base_branch`: {}" => {
            "不知道 {} 的基础分支：{} 是它自己的分支，而主检出正在这个分支上；\
             请把主检出切到基础分支，或在 `[worktree]` 里设置 `base_branch`：{}"
        }
        "{} stays in Review: its repository {} is not there, so nobody can tell whether its work \
         is merged; bring that directory back, for example by mounting its disk, then accept the \
         item again" => {
            "{} 留在“评审”：找不到它的仓库目录 {}，无法确认它的内容是否已经合并；\
             先让这个目录回来（例如挂载它所在的磁盘），再重新接受该工作项"
        }
        "{} has no worktree on this machine, so there is nothing to check or to report here" => {
            "{} 在这台机器上没有 worktree，这里没有可以校验或报告的内容"
        }
        "{} came from the main machine of its board, which needs a Completion Report" => {
            "{} 来自看板的主机，主机需要一份完工报告"
        }
        "no agent has started to work on {} yet, so there is nothing to report" => {
            "还没有 Agent 开始做 {}，没有可以报告的内容"
        }
        "the main machine does not wait for {} from here any more; what was committed stays on its branch" => {
            "主机不再等待这台机器上的 {}；已提交的内容保留在它的分支上"
        }
        "{} needs a worktree of its own; this is not a Git working tree: {}" => {
            "{} 必须有自己的 worktree；这里不是 Git 仓库：{}"
        }
        "no base branch: the main checkout is not on a branch; \
         set [worktree] base_branch: {}" => {
            "没有基础分支：主检出不在任何分支上；请设置 [worktree] base_branch：{}"
        }
        "base branch {} does not exist or has no commit yet; create it, \
         or set [worktree] base_branch to another local branch: {}" => {
            "基础分支 {} 不存在或还没有提交；请创建它，\
             或把 [worktree] base_branch 设为另一个本地分支：{}"
        }
        "base branch {} is not a local branch (it may be a remote-tracking branch or a tag), \
         so nothing can be merged into it; set [worktree] base_branch to the local branch to \
         merge into: {}" => {
            "基础分支 {} 不是本地分支（它可能是远程跟踪分支或标签），无法把工作合并进去；\
             请把 [worktree] base_branch 设为要合并进的本地分支：{}"
        }
        "base branch {} is not a local branch (it may be a remote-tracking branch or a tag), \
         so another machine cannot follow it; set [worktree] base_branch to the local branch \
         to follow: {}" => {
            "基础分支 {} 不是本地分支（它可能是远程跟踪分支或标签），另一台机器无法跟随它；\
             请把 [worktree] base_branch 设为要跟随的本地分支：{}"
        }
        "{} was started from {} and still records it as its base branch while its branch {} \
         exists, so [worktree] base_branch does not apply to it; {} is not a local branch in \
         {} (it may be a remote-tracking branch or a tag), so another machine cannot follow \
         it; set [worktree] base_branch to the local branch to follow, and to keep the work \
         on {}, run `{}`, which continues from that local branch" => {
            "{} 启动时使用的基础分支 {} 在工作项分支 {} 仍然存在时会一直被沿用，\
             所以 [worktree] base_branch 对它不起作用；{} 不是 {} 中的本地分支\
             （它可能是远程跟踪分支或标签），另一台机器无法跟随它；\
             请把 [worktree] base_branch 设为要跟随的本地分支；\
             若要保留 {} 上的进度并从这个本地分支继续，\
             请运行 `{}`"
        }
        "{} was started from {}, which no longer exists; restore that branch, \
         or remove the item's worktree and its branch {} to start over" => {
            "{} 启动时的基础分支 {} 已不存在；请恢复该分支，\
             或删除工作项的 worktree 和分支 {} 后重新开始"
        }
        "branch {} is checked out in the main checkout; \
         switch it away before starting {}: {}" => {
            "分支 {} 正在主检出里使用；请先把主检出切到别的分支，再启动 {}：{}"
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
        "{} depends on work that is not in {} as far as Git can tell: {}" => {
            "{} 依赖的改动还不在 {} 里（按 Git 的记录）：{}"
        }
        "no description" => "没有描述",
        "not estimated" => "没有估点",
        "{} points is above {}; split it" => "{} 点超过上限 {}，请拆分",
        "{} open dependency" | "{} open dependencies" => "{} 个依赖未完成",
        "{} (reviewer: {})" => "{}（审核者：{}）",
        "{} (reviewer marked it unmet)" => "{}（审核者认为未满足）",
        "{} (`{}` exit {}){}" => "{}（`{}` 退出码 {}）{}",
        "{} (`{}` did not finish){}" => "{}（`{}` 没有运行完）{}",
        // Why the Base Branch of another Machine did not follow, and what to do there.
        "the commits have not arrived yet" => "提交还没有到齐",
        "the main machine sends them again by itself" => "主机会自动重新发送",
        "there is no branch {} there" => "那台机器上没有分支 {}",
        "create the branch on {} or choose another base branch" => {
            "请在 {} 上创建这个分支，或改用别的基础分支"
        }
        "a merge, rebase or cherry-pick is not finished there" => {
            "那台机器上有一个 merge、rebase 或 cherry-pick 没有完成"
        }
        "finish or abort it on {}" => "请在 {} 上完成或中止它",
        "the branch has commits of its own that the main machine does not have" => {
            "那台机器上的分支有自己的提交，主机没有这些提交"
        }
        "merge or reset them on {} if you want it to follow" => {
            "如果希望分支跟上，请在 {} 上合并或重置这些提交"
        }
        "the history was rewritten on the main machine" => "主机改写了历史",
        "on {} run `git reset --keep hub/{}` if you need none of the old commits" => {
            "如果不需要旧提交，请在 {} 上运行 `git reset --keep hub/{}`"
        }
        "the checkout has uncommitted changes" => "那台机器上的检出有未提交的改动",
        "commit, stash or undo them on {}" => "请在 {} 上提交、贮藏或撤销这些改动",
        "untracked files are in the way of new files" => "未跟踪的文件占着新文件的位置",
        "move, remove or ignore them on {}" => "请在 {} 上移走、删除或忽略这些文件",
        "some files could not be put back after a failed update" => {
            "上次更新失败，有些文件没能恢复原样"
        }
        "on {} follow the reason to commit, stash or undo the files" => {
            "请在 {} 上按原因里的说明提交、贮藏或撤销这些文件"
        }
        "writing files failed" => "写文件失败",
        "check disk space or Git LFS on {}; it tries again by itself" => {
            "请检查 {} 上的磁盘空间或 Git LFS；它会自动重试"
        }
        "Git is too old there" => "那台机器上的 Git 版本太旧",
        "update Git on {}" => "请更新 {} 上的 Git",
        "the update has made no progress for a long time" => "更新很久没有进展",
        "check for a long merge or a stuck Git on {}; it tries again by itself" => {
            "请检查 {} 上是否有耗时的合并或卡住的 Git；它会自动重试"
        }
        "the branch did not follow there" => "那台机器上的分支没有跟上",
        "run `herdr-scrum hub status` on {}" => "请在 {} 上运行 `herdr-scrum hub status`",
        "up to date" => "已跟上",
        "has commits of its own" => "有自己的提交",
        "not behind" => "没有落后",
        "not behind, with commits of its own" => "没有落后，并且有自己的提交",
        "{} commit behind, with commits of its own" | "{} commits behind, with commits of its own" => {
            "落后 {} 个提交，并且有自己的提交"
        }
        "{} commit behind" | "{} commits behind" => "落后 {} 个提交",
        "stays as it is" => "保持原样",
        "{} on {}: {}; {}; {}" => "{} 在 {} 上：{}；{}；{}",
        "{} does not follow" => "{} 没有跟上",
        // Misc
        "yes" => "是",
        "no" => "否",
        "empty" => "空",
        // The guide in place of the cards
        " No items yet " => " 还没有工作项 ",
        "Press {} to create an item" => "按 {} 新建工作项",
        "Press {} to plan a sprint with the planner" => "按 {} 和规划器一起规划冲刺",
        "Press {} to see all keys" => "按 {} 查看所有按键",
        " Filter " => " 过滤 ",
        "No item in this view matches the filter" => "当前视图里没有匹配过滤条件的工作项",
        "Press {} to clear the filter" => "按 {} 清除过滤",
        "◀ start now ▶" => "◀ 立即开始 ▶",
        "◀ plan only ▶" => "◀ 仅计划 ▶",
        // Sentences from another Machine and from errors, in the words of the board.
        // The placeholders that are the names of Machines stay as they are.
        "board {} can only be changed on its main machine {}" => "看板 {} 只能在它的主机 {} 上修改",
        "board {} can only be changed on its main machine {}; here, only the agent of {} changes that item, from its pane or its worktree" => "看板 {} 只能在它的主机 {} 上修改；在这里，只有 {} 的 Agent 能修改这个工作项，从它的窗格或 worktree 修改",
        "bulk Done is disabled while [finalize] is enabled" => "启用 [finalize] 时不能批量标记完成",
        "the agent of {} is gone: its Herdr session {} has ended" => "{} 的 Agent 已经不在：它的 Herdr 会话 {} 已结束",
        "{} is archived; restore it first" => "{} 已归档；请先恢复它",
        "{} is archived; unarchive it before requesting a review" => "{} 已归档；请先取消归档再请求审核",
        "{} is assigned to the machine {}, so it cannot be started here" => "{} 已分配给机器 {}，不能在这里启动",
        "{} is assigned to the machine {}, so it cannot be started here, and its board is not shared with other machines" => "{} 已分配给机器 {}，不能在这里启动，而且它的看板没有和其他机器共享",
        "{} cannot be started on {}, which has been away for {}" => "{} 不能在 {} 上启动：这台机器已离开 {}",
        "{} cannot be started on {}, which gets no new items: `[machines.{}] assign = false` in config.toml" => "{} 不能在 {} 上启动，不给它分配新的工作项：配置里写了 `[machines.{}] assign = false`",
        "{} cannot be started on {}, which has not joined the board {}" => "{} 不能在 {} 上启动：它还没有加入看板 {}",
        "{} is {}; move it to Review before requesting a review" => "{} 处于“{}”状态；请求审核前请先把它移到“评审”",
        "{} is {}; only Review items can be finalized" => "{} 处于“{}”状态；只有“评审”中的工作项可以收尾",
        "{} is already linked to agent {} / pane {}" => "{} 已经关联到 Agent {} / 窗格 {}",
        "{} stays in Review: {} is Waiting for Approval; answer it first (`herdr agent focus {}`), then return the item again" => "{} 留在“评审”：{} 正在等待你确认；请先回答它（`herdr agent focus {}`），再重新退回工作项",
        "{} stays in Review: cannot tell whether its agent is still running" => "{} 留在“评审”：无法判断它的 Agent 是否还在运行",
        "{} is not in the start queue" => "{} 不在启动队列里",
        "another worktree of {} is still being created; start the item again later" => "{} 的另一个 worktree 还在创建；请稍后再次启动这个工作项",
        "another start is preparing {} at the moment" => "另一个启动正在准备 {}",
        "the worktree of {} has uncommitted changes, so it stays as it is; commit or remove them first: {}" => "{} 的 worktree 里有未提交的改动，所以保持原样；请先提交或删除它们：{}",
        "worktree mode needs a Git repository, but {} is not a Git working tree; use a Git-backed board, or set workspace_mode = \"shared\" or \"per-item\"" => "worktree 模式需要 Git 仓库，但 {} 不是 Git 工作树；请使用由 Git 管理的看板，或设置 workspace_mode = \"shared\" 或 \"per-item\"",
        "{} needs a worktree of its own, but {} is not a Git working tree" => "{} 需要自己的 worktree，但 {} 不是 Git 工作树",
        "no base branch: the main checkout of {} is not on a branch; set [worktree] base_branch" => "没有基础分支：{} 的主检出目录不在任何分支上；请设置 [worktree] base_branch",
        "base branch {} does not exist in {} or has no commit yet; create it, or set [worktree] base_branch to another local branch" => "基础分支 {} 在 {} 里不存在或还没有提交；请创建它，或把 [worktree] base_branch 设为另一个本地分支",
        "base branch {} is not a local branch in {} (it may be a remote-tracking branch or a tag), so nothing can be merged into it; set [worktree] base_branch to the local branch to merge into" => "基础分支 {} 在 {} 里不是本地分支（它可能是远程跟踪分支或 tag），所以不能把内容合并进去；请把 [worktree] base_branch 设为要合并进的本地分支",
        "base branch {} is not a local branch in {} (it may be a remote-tracking branch or a tag), so another machine cannot follow it; set [worktree] base_branch to the local branch to follow" => "基础分支 {} 在 {} 里不是本地分支（它可能是远程跟踪分支或 tag），所以另一台机器无法跟随它；请把 [worktree] base_branch 设为要跟随的本地分支",
        "branch {} is checked out in the main checkout {}; switch it away before starting {}" => "分支 {} 已在主检出目录 {} 中检出；请在启动 {} 之前切换开",
        "domain error: {}" => "数据错误：{}",
        "transition error: {}" => "状态转换错误：{}",
        "item must be Ready before starting (currently {})" => "工作项必须先处于“就绪”才能启动（现在是“{}”）",
        "item must be in Review before reviewing (currently {})" => "工作项必须处于“评审”才能审核（现在是“{}”）",
        "{} is {}; only In Progress and Review items can be checked" => "{} 处于“{}”状态；只有“进行中”或“评审”的工作项可以校验",
        "item {} has a pending finalize; finish or cancel it before starting a review" => "工作项 {} 还有一个等待中的收尾；请先完成或取消它，再开始审核",
        "item {} already has a pending review" => "工作项 {} 已经有一个等待中的审核",
        "item {} has no pending review" => "工作项 {} 没有等待中的审核",
        "item {} was reported again, left Review, or somebody else deals with it" => "工作项 {} 又报告了完工、已经离开“评审”，或者已由别人处理",
        "review token for {} does not match the reviewer's token" => "{} 的审核令牌和审核者的令牌不一致",
        "item {} cannot be reviewed by its own implementing agent" => "工作项 {} 不能由实现它的 Agent 自己审核",
        "item {} has a pending agent review; finish or cancel it before finalizing" => "工作项 {} 还有一个等待中的 Agent 审核；请先完成或取消它，再收尾",
        "item {} already has a pending finalize" => "工作项 {} 已经有一个等待中的收尾",
        "item {} has no pending finalize" => "工作项 {} 没有等待中的收尾",
        "finalize token for {} does not match the finalizer's token" => "{} 的收尾令牌和收尾 Agent 的令牌不一致",
        "item {} is not in the merge queue any more" => "工作项 {} 已经不在合并队列里",
        "the agent of {} has reported once more while it was being merged" => "{} 的 Agent 在合并期间又报告了完工",
        "what was prepared ahead for {} has changed" => "为 {} 提前准备的内容已经变了",
        "{} is already in the start queue ({})" => "{} 已经在启动队列里（{}）",
        "another process is starting the agent of {} at the moment" => "另一个进程正在启动 {} 的 Agent",
        "{} is linked to {} on this computer" => "{} 已经在这台电脑上关联到 {}",
        "{} is being worked on at {}, so its checks run there" => "{} 正在 {} 上处理，所以校验在那里运行",
        "dispatch {} is over" => "派发 {} 已经结束",
        "item {} is not in the start queue any more" => "工作项 {} 已经不在启动队列里",
        "follow-up not found: #{}" => "找不到遗留事项 #{}",
        "follow-up #{} is already filed as {}" => "遗留事项 #{} 已转为 {}",
        "{} is {}; steps can only be reported while an item is In Progress" => "{} 处于“{}”状态；只有“进行中”的工作项可以报告步骤",
        "no items to move" => "没有要移动的工作项",
        "item {} cannot be its own parent" => "工作项 {} 不能作为自己的父项",
        "parenting {} under {} would create a cycle" => "把 {} 放到 {} 下面会形成循环",
        "due date must be YYYY-MM-DD: {}" => "截止日必须是 YYYY-MM-DD：{}",
        "source and target boards are the same" => "源看板和目标看板是同一个",
        "target board {} is archived; unarchive it first" => "目标看板 {} 已归档；请先取消归档",
        "no active sprint on board {}" => "看板 {} 上没有进行中的冲刺",
        "an active sprint already exists: {}" => "已经有一个进行中的冲刺：{}",
        "a cancelled sprint needs a reason (--reason)" => "取消冲刺需要写原因（--reason）",
        "invalid dates on sprint {}" => "冲刺 {} 的日期无效",
        "sprint not found: {}" => "找不到冲刺 {}",
        "sprint {} is closed and cannot be edited" => "冲刺 {} 已关闭，不能编辑",
        "sprint {} is cancelled and cannot be edited" => "冲刺 {} 已取消，不能编辑",
        "a sprint named {} already exists" => "已经有一个名为 {} 的冲刺",
        "sprint name must not be empty" => "冲刺名不能为空",
        "a sprint plan must contain at least one item" => "冲刺计划至少要有一个工作项",
        "the board has no active Product Goal" => "这块看板没有进行中的产品目标",
        "the Product Goal must not be empty" => "产品目标不能为空",
        "the board already has an active Product Goal ({}); mark it achieved or abandoned first" => "这块看板已经有一个进行中的产品目标（{}）；请先把它标记为已达成或已放弃",
        "board slug already exists: {}" => "看板标识已经存在：{}",
        "board name must not be empty" => "看板名不能为空",
        "board not found: {}" => "找不到看板 {}",
        "board {} is shared: your other machines can see it, and the hub has a copy" => "看板 {} 已共享：你的其他机器能看到它，同步服务上也有一份",
        "board {} is joined: a board of another machine is shown in its place" => "看板 {} 已接入：这里显示的是另一台机器的看板",
        "board {} already has {} item(s) here" => "看板 {} 在这里已经有 {} 个工作项",
        "the board is already joined here, in {}" => "这块看板已经接入这里，在 {} 里",
        "the copy is from a newer version of herdr-scrum (database version {})" => "这份副本来自更新版本的 herdr-scrum（数据库版本 {}）",
        "board slug \"{}\" is not valid: a slug has lowercase letters, digits and single hyphens in between, such as herdr-scrum" => "看板标识“{}”无效：标识只能用小写字母、数字和单个连字符，例如 herdr-scrum",
        "the difficulty must be one of {}" => "难度必须是以下之一：{}",
        "the steps must be two numbers like 2/5: how many are done, and how many there are" => "步骤要写成两个数字，例如 2/5：已完成多少步、一共有多少步",
        "{} steps cannot be done if there are only {}" => "{} 步已完成，但总共只有 {} 步",
        "{}: running the DoD checks in tab {}" => "{}：正在标签页 {} 中运行完成定义校验",
        "{}: the DoD checks have already passed" => "{}：完成定义校验已经通过",
        "{}: the DoD checks have already passed on commit {}" => "{}：完成定义校验已经在提交 {} 上通过",
        "{}: the DoD checks have no result: {}; `item check {}` runs them again" => "{}：完成定义校验没有结果：{}；运行 `item check {}` 可以重新校验",
        "{}: starting a Reviewer from tab {}" => "{}：正在从标签页 {} 启动审核者",
        "{}: its Reviewer has stopped without a verdict; checking its quota in tab {}" => "{}：它的审核者没有给出结论就停下了；正在标签页 {} 中检查它的额度",
        "{}: returning it for Rework from tab {}" => "{}：正在从标签页 {} 把它退回返工",
        "{}: accepting it from tab {}" => "{}：正在从标签页 {} 接受它",
        "{}: its turn to be merged; starting a Finalizer from tab {}" => "{}：轮到合并；正在从标签页 {} 启动收尾 Agent",
        "{}: next after {}; starting a Finalizer from tab {} that prepares it ahead" => "{}：排在 {} 之后；正在从标签页 {} 启动收尾 Agent 来提前准备它",
        "{}: its turn to be started; starting it from tab {}" => "{}：轮到启动；正在从标签页 {} 启动它",
        "{}: its turn to be started; dispatched to {}" => "{}：轮到启动；已派发给 {}",
        "{}: the next sync starts it ({})" => "{}：下次同步时会启动它（{}）",
        "{}: the next sync starts its Finalizer ({})" => "{}：下次同步时会启动它的收尾 Agent（{}）",
        "{}: the next sync prepares it ahead ({})" => "{}：下次同步时会提前准备它（{}）",
        "{}: the next sync starts the DoD checks ({})" => "{}：下次同步时会启动完成定义校验（{}）",
        "{}: the next sync starts a Reviewer ({})" => "{}：下次同步时会启动审核者（{}）",
        "{}: the next sync checks the quota of its Reviewer ({})" => "{}：下次同步时会检查它的审核者额度（{}）",
        "{}: the next sync returns it for Rework ({})" => "{}：下次同步时会把它退回返工（{}）",
        "{}: the next sync accepts it ({})" => "{}：下次同步时会接受它（{}）",
        "its agent runs in another Herdr session" => "它的 Agent 在另一个 Herdr 会话里运行",
        "{} is being merged; Automatic Review looks for new commits after that" => "{} 正在合并；合并之后自动审核会查找新的提交",
        "{}: Automatic Review begins once the Finalizer of its last merge is gone" => "{}：上一次合并的收尾 Agent 离开后，自动审核就会开始",
        "{} needs you: {}" => "{} 需要你处理：{}",
        "aging: in progress for {}" => "在“进行中”已停留 {}",
        "aging: in review for {}" => "在“评审”已停留 {}",
        "aging for {}" => "已停留 {}",
        "impediment for {}" => "阻塞已持续 {}",
        "waiting for approval for {}" => "等待你确认已持续 {}",
        "agent {} waiting for approval for {}" => "Agent {} 等待你确认已持续 {}",
        "reviewer {} waiting for approval for {}" => "审核者 {} 等待你确认已持续 {}",
        "finalizer {} waiting for approval for {}" => "收尾 Agent {} 等待你确认已持续 {}",
    }
}

#[cfg(test)]
mod tests {
    use super::super::status_text::placeholders;
    use super::*;

    #[test]
    fn a_translation_takes_the_same_values() {
        for (english, chinese) in TRANSLATIONS {
            assert_eq!(placeholders(english), placeholders(chinese), "{english}");
        }
    }

    #[test]
    fn a_translation_is_in_chinese() {
        let is_chinese = |character: char| ('\u{4e00}'..='\u{9fff}').contains(&character);
        // Some templates only have punctuation around their values.
        let has_words =
            |text: &str| text.contains(|character: char| character.is_ascii_alphabetic());
        // An agent is an Agent in Chinese as well.
        let has_words = |text: &str| has_words(text) && text != "agent";
        for (english, chinese) in TRANSLATIONS.iter().filter(|(text, _)| has_words(text)) {
            assert!(chinese.contains(is_chinese), "{english} => {chinese}");
        }
    }
    #[test]
    fn the_finalizer_is_called_by_the_glossary_term_everywhere() {
        TEST_LOCALE.set(Some(Locale::Zh));
        for text in [
            "its finalizer is gone",
            "starting its finalizer was interrupted",
            "its finalizer had not started when its turn came",
            "starting its Finalizer was interrupted",
        ] {
            let shown = tr(text);
            assert!(shown.contains("收尾 Agent"), "{text} => {shown}");
            assert!(!shown.contains("完成者"), "{text} => {shown}");
        }
        TEST_LOCALE.set(None);
    }

    #[test]
    fn the_queue_hint_keeps_the_condition_on_the_machine() {
        TEST_LOCALE.set(Some(Locale::Zh));
        let shown = tr(
            "Its agent starts by itself once every dependency is Done and a machine that gets new items is online and has room. The queue chooses that machine.",
        );
        assert!(shown.contains("接新工作项"), "{shown}");
        assert!(shown.contains("能接受这一项"), "{shown}");
        assert!(shown.contains("在线"), "{shown}");
        assert!(shown.contains("有空位"), "{shown}");
        TEST_LOCALE.set(None);
    }

    #[test]
    fn the_review_found_the_same_term_in_every_entry() {
        TEST_LOCALE.set(Some(Locale::Zh));
        for (english, wanted, unwanted) in [
            (
                "the hub does not accept this computer any more; run `herdr-scrum hub connect` with a new connection code",
                "这台电脑",
                Some("这台机器"),
            ),
            (
                "{} has herdr-scrum {} (database version {}), which is newer than {} here ({}); update the plugin on this computer",
                "这台电脑上的插件",
                Some("这台机器"),
            ),
            (
                "{} is not shown on this computer any more. It is still on its main machine.",
                "这台电脑",
                Some("这台机器"),
            ),
            (
                "arrived from {}, on its way into Review",
                "正在进入评审",
                Some("审核"),
            ),
            ("progress in Review: {}", "“评审”里的进度", Some("Review")),
            (
                "not delivered by {}, the agent is Waiting for Approval: {}",
                "正在等待你确认",
                Some("等人确认"),
            ),
            (
                "Agent reported completion; verify the acceptance criteria.",
                "报告了完工",
                Some("报告已完成"),
            ),
            (
                "no item matches the filter",
                "匹配过滤条件",
                Some("没有匹配的工作项"),
            ),
            (
                "block (reason) / unblock (note)",
                "解除阻塞",
                Some("解除(备注)"),
            ),
            ("link workspace/tab/pane/agent / unlink", "解除关联", None),
            (
                "skip to Retrospective",
                "跳过，直接整理回顾",
                Some("跳到回顾"),
            ),
        ] {
            let shown = tr(english);
            assert!(shown.contains(wanted), "{english} => {shown}");
            if let Some(unwanted) = unwanted {
                assert!(!shown.contains(unwanted), "{english} => {shown}");
            }
        }
        TEST_LOCALE.set(None);
    }

    #[test]
    fn what_no_machine_takes_is_told_from_what_there_is_to_choose() {
        TEST_LOCALE.set(Some(Locale::Zh));
        let takes = [
            "no machine takes it",
            "queued to start · no machine takes it",
            "already queued · no machine takes it",
        ]
        .map(|template| translate(&Message::new(template, [])));
        for text in &takes {
            assert!(text.contains("没有机器接受"), "{text}");
        }
        let choose = translate(&Message::new("no machine to choose", []));
        assert_eq!(choose, "没有可选的机器");
        TEST_LOCALE.set(None);
    }
}
