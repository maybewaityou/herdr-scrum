use jiff::{Timestamp, ZonedDateTime, civil::Date, tz::TimeZone};
use ratatui::Frame;
use ratatui::layout::{Alignment, Constraint, Direction, Layout, Position, Rect};
use ratatui::style::{Color, Modifier, Style};
use ratatui::symbols::Marker;
use ratatui::text::{Line, Span};
use ratatui::widgets::{
    Axis, Block, BorderType, Borders, Cell, Chart, Clear, Dataset, GraphType, List, ListItem,
    ListState, Paragraph, Row, Table, Wrap,
};

use crate::domain::{
    DodEntryStatus, DodStatus, FinalizeState, GoalOutcome, Item, ItemEvent, ItemFinalize,
    ItemReview, ReviewState, Sprint, SprintSnapshot, SprintState, Status,
};
use crate::service::StandupItem;
use crate::tui::app::{
    BatchMovePicker, BoardView, BurndownView, CfdView, ChatRole, CloseSprintPreview, Dropdown,
    ItemDetailView, LinkField, LinkForm, Modal, MovePicker, NewItemField, NewItemForm, NoteAction,
    NoteForm, PendingArchive, PlannerPreview, PromptForm, RenameForm, SpawnKind, SprintEditField,
    SprintEditForm, SprintField, SprintForm, SprintHistory, SprintMode, SprintReviewView,
    SprintView, StandupView, StartField, StartForm, StartMode, SwimlaneGroup, SwimlaneView,
    visible_event_note,
};

// Colour palette. The default is Tokyo Night (Night variant); `mono` keeps
// the layout but uses only terminal-default colours.
#[derive(Debug, Clone, Copy)]
struct Theme {
    accent: Color,
    on_accent: Color,
    selection_bg: Color,
    hint_key: Color,
    hint_text: Color,
}

impl Theme {
    fn tokyo() -> Self {
        Self {
            accent: Color::Rgb(0x7a, 0xa2, 0xf7),
            on_accent: Color::Rgb(0x1a, 0x1b, 0x26),
            selection_bg: Color::Rgb(0x28, 0x34, 0x57),
            hint_key: Color::Rgb(0x7d, 0xcf, 0xff),
            hint_text: Color::Rgb(0xc0, 0xca, 0xf5),
        }
    }

    fn mono() -> Self {
        Self {
            accent: Color::White,
            on_accent: Color::Black,
            selection_bg: Color::DarkGray,
            hint_key: Color::White,
            hint_text: Color::Gray,
        }
    }
}

static THEME: std::sync::OnceLock<Theme> = std::sync::OnceLock::new();

/// Select the TUI palette once, before the first draw. Unknown names fall
/// back to the default Tokyo Night palette.
pub fn set_theme(name: &str) {
    let theme = match name.trim().to_ascii_lowercase().as_str() {
        "mono" | "monochrome" => Theme::mono(),
        _ => Theme::tokyo(),
    };
    let _ = THEME.set(theme);
}

/// Localized label for a status, for use in TUI messages.
pub fn status_label(status: Status) -> &'static str {
    tr(status.label())
}

/// Fill `{}` placeholders in a translated template, left to right.
fn fill(template: &'static str, values: &[String]) -> String {
    let mut output = tr(template).to_string();
    for value in values {
        output = output.replacen("{}", value, 1);
    }
    output
}

fn theme() -> Theme {
    *THEME.get_or_init(Theme::tokyo)
}

fn accent() -> Color {
    theme().accent
}

fn on_accent() -> Color {
    theme().on_accent
}

fn selection_bg() -> Color {
    theme().selection_bg
}

fn hint_key() -> Color {
    theme().hint_key
}

fn hint_text() -> Color {
    theme().hint_text
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Locale {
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

fn locale() -> Locale {
    *LOCALE.get_or_init(|| Locale::En)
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
        "New" => "新建",
        "Move" => "移动",
        "Start" => "启动",
        "Prompt" => "消息",
        "Filter" => "过滤",
        "Reload" => "刷新",
        "Help" => "帮助",
        "Quit" => "退出",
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
        "scroll details" => "滚动详情",
        "details top / bottom" => "详情顶部 / 底部",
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
        "start Ready item as tab + agent" => "把 Ready 项作为标签页 + Agent 启动",
        "prompt the item's linked agent" => "向已关联 Agent 发送消息",
        "mark Done (human confirm)" => "标记完成(需人工确认)",
        "mark Done (human confirm; runs finalize when configured)" => {
            "标记完成(需人工确认;配置 finalize 时先合并并清理)"
        }
        "block (reason) / unblock (note)" => "阻塞(原因)/解除(备注)",
        "rename item" => "重命名工作项",
        "link workspace/tab/pane/agent / unlink" => "关联工作区/标签页/窗格/Agent / 解除",
        "focus item's agent pane" => "聚焦工作项的 Agent 窗格",
        "plan selected item" => "把选中项加入冲刺",
        "start or plan a sprint" => "开始或计划冲刺",
        "edit the viewed active/planned sprint" => "编辑当前查看的活跃/计划冲刺",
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
        "sprint history / all items" => "冲刺历史 / 全部工作项",
        "request an independent agent review" => "请求独立的 Agent 审核",
        "reviewing" => "审核中",
        "agent approved" => "Agent 已通过",
        "Definition of Done" => "完成定义",
        "Sprint Goal" => "冲刺目标",
        "overdue {}d · X to close" => "已超期 {} 天 · 按 X 关闭",
        "scope" => "范围",
        "not ready" => "未就绪",
        "Sprint Review" => "冲刺评审",
        "feedback" => "反馈",
        "Enter add · Esc cancel" => "Enter 添加 · Esc 取消",
        "a add feedback · w write docs/review · r refresh · Esc close" => {
            "a 添加反馈 · w 写入 docs/review · r 刷新 · Esc 关闭"
        }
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
        "checks run when you accept" => "接受时运行校验命令",
        "serves the Sprint Goal" => "服务于冲刺目标",
        "Agent review approved; verify the acceptance criteria." => {
            "Agent 审核已通过；请核对验收标准。"
        }
        "Agent reported completion; verify the acceptance criteria." => {
            "Agent 报告已完成；请核对验收标准。"
        }
        "agent rejected" => "Agent 已驳回",
        "review cancelled" => "审核已取消",
        "review" => "审核",
        "finalizing" => "收尾中",
        "finalized" => "已完成合并与清理",
        "finalize failed" => "收尾失败",
        "finalize cancelled" => "收尾已取消",
        "daily standup" => "每日站会",
        "burndown for the active/closed sprint" => "活跃/最近关闭冲刺的燃尽图",
        "cumulative flow for the active/closed sprint" => "活跃/最近关闭冲刺的累积流图",
        "swimlanes by kind/label/agent" => "按类型/标签/Agent 的泳道图",
        "sprint review: increment + feedback" => "冲刺评审:增量与反馈",
        "requirements → sprint planner" => "需求 → 冲刺规划器",
        "reload board" => "刷新看板",
        "undo the last single-item move" => "撤销上一次单项移动",
        "toggle this help" => "显示/隐藏帮助",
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
        "apply / exit" => "应用 / 退出",
        // Form labels
        "Title" => "标题",
        "Kind" => "类型",
        "Priority" => "优先级",
        "Sprint" => "冲刺",
        "Points" => "点数",
        "Labels" => "标签",
        "Description" => "描述",
        "Acceptance" => "验收",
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
        "This clears workspace, pane and agent." => "这会清除工作区、窗格与 Agent 关联。",
        "last 24h" => "最近 24 小时",
        "Close {}?" => "关闭 {}?",
        "{} done item(s) · {} points counted as velocity" => "{} 个已完成项 · {} 点计入速率",
        "{} unfinished item(s) return to the backlog" => "{} 个未完成项返回 Backlog",
        "{} archived item(s) stay archived ({} points)" => "{} 个已归档项保持归档({} 点)",
        "All items" => "全部工作项",
        "velocity" => "速率",
        "active" => "活跃",
        "closed" => "已关闭",
        "planned" => "计划中",
        "Reason" => "原因",
        "Note" => "备注",
        "Board name:" => "看板名称:",
        "[ Create item ]" => "[ 新建工作项 ]",
        "[ Start ]" => "[ 启动 ]",
        "[ Link ]" => "[ 关联 ]",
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
        "selection cleared" => "已清除选择",
        "nothing to undo" => "没有可撤销的操作",
        "no items marked" => "没有已标记的工作项",
        "mark items with Space before archiving" => "归档前请先用 Space 标记工作项",
        "move cancelled" => "已取消移动",
        "batch move cancelled" => "已取消批量移动",
        "no active sprint" => "无活跃冲刺",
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
            "历史冲刺为只读 · 按 V 选择 All items 再编辑"
        }
        "some marked items are not visible; reload with r" => "部分标记项不可见;按 r 刷新",
        "the marked items have no legal move in common" => "已标记项没有共同的合法流转",
        // Misc
        "yes" => "是",
        "no" => "否",
        "empty" => "空",
        "◀ start now ▶" => "◀ 立即开始 ▶",
        "◀ plan only ▶" => "◀ 仅计划 ▶",
        _ => text,
    }
}

/// Fixed two-cell card gutter: one cell for the selection arrow, one for the
/// gap after it. Both selected and unselected rows reserve it, so changing
/// the selection never shifts the card text sideways.
const CARD_GUTTER: &str = "  ";

pub fn draw(frame: &mut Frame, view: &BoardView) {
    if view.planner_open {
        draw_planner(frame, view, frame.area());
        if let Some(preview) = &view.planner_preview {
            draw_planner_preview(frame, view, preview, frame.area());
        }
        return;
    }

    let chunks = Layout::default()
        .direction(Direction::Vertical)
        .constraints([
            Constraint::Length(3),
            Constraint::Min(6),
            Constraint::Length(9),
            Constraint::Length(1),
        ])
        .split(frame.area());

    draw_header(frame, view, chunks[0]);
    draw_columns(frame, view, chunks[1]);
    draw_details(frame, view, chunks[2]);
    draw_footer(frame, chunks[3]);

    // Paint bottom-up so the overlay that owns the keyboard is on top.
    for modal in view.open_modals().into_iter().rev() {
        draw_modal(frame, view, modal);
    }
}

fn draw_modal(frame: &mut Frame, view: &BoardView, modal: Modal) {
    let area = frame.area();
    match modal {
        // Full-screen; drawn by `draw` before the board.
        Modal::Planner | Modal::PlannerPreview => {}
        Modal::ItemDetail => {
            if let Some(detail) = &view.item_detail {
                draw_item_detail(frame, view, detail, area);
            }
        }
        Modal::PromptPreview => {
            if let Some(prompt) = &view.prompt_preview {
                draw_prompt_preview(frame, prompt, area);
            }
        }
        Modal::PendingUnlink => {
            if let Some(key) = &view.pending_unlink {
                draw_unlink_modal(frame, key, area);
            }
        }
        Modal::MovePicker => {
            if let Some(picker) = &view.move_picker {
                draw_move_picker(frame, picker, area);
            }
        }
        Modal::BatchMove => {
            if let Some(picker) = &view.batch_move {
                draw_batch_move_picker(frame, picker, area);
            }
        }
        Modal::StartForm => {
            if let Some(form) = &view.start_form {
                draw_start_form(frame, form, area);
            }
        }
        Modal::LinkForm => {
            if let Some(form) = &view.link_form {
                draw_link_form(frame, form, area);
            }
        }
        Modal::NoteForm => {
            if let Some(form) = &view.note_form {
                draw_note_form(frame, form, area);
            }
        }
        Modal::PromptForm => {
            if let Some(form) = &view.prompt_form {
                draw_prompt_form(frame, form, area);
            }
        }
        Modal::RenameForm => {
            if let Some(form) = &view.rename_form {
                draw_rename_form(frame, form, area);
            }
        }
        Modal::SprintForm => {
            if let Some(form) = &view.sprint_form {
                draw_sprint_form(frame, form, area);
            }
        }
        Modal::SprintEditForm => {
            if let Some(form) = &view.sprint_edit_form {
                draw_sprint_edit_form(frame, form, area);
            }
        }
        Modal::PendingCloseSprint => {
            if let Some(preview) = &view.pending_close_sprint {
                draw_close_sprint_modal(frame, preview, area);
            }
        }
        Modal::SprintHistory => {
            if let Some(history) = &view.sprint_history {
                draw_sprint_history(frame, history, &view.sprints, view.sprint_view, area);
            }
        }
        Modal::NewItem => {
            if let Some(form) = &view.new_item {
                draw_new_item_modal(frame, form, area);
            }
        }
        Modal::Dropdown => {
            if let Some(dropdown) = &view.dropdown {
                draw_dropdown(frame, dropdown, area);
            }
        }
        Modal::Standup => {
            if let Some(standup) = &view.standup {
                draw_standup(frame, standup, area);
            }
        }
        Modal::SprintReview => {
            if let Some(review) = &view.sprint_review {
                draw_sprint_review(frame, review, area);
            }
        }
        Modal::Burndown => {
            if let Some(burndown) = &view.burndown {
                draw_burndown(frame, burndown, area);
            }
        }
        Modal::Cfd => {
            if let Some(cfd) = &view.cfd {
                draw_cfd(frame, cfd, area);
            }
        }
        Modal::Swimlane => {
            if let Some(swimlane) = &view.swimlane {
                draw_swimlane(frame, swimlane, area);
            }
        }
        Modal::PendingDone => {
            if let Some(key) = &view.pending_done {
                let item = view.items.iter().find(|item| &item.key == key);
                let approved = item
                    .and_then(|item| view.reviews.get(&item.id))
                    .is_some_and(|review| review.state == ReviewState::Approved);
                let dod = item.and_then(|item| view.dod.get(&item.id));
                draw_done_modal(frame, key, approved, dod, area);
            }
        }
        Modal::PendingArchive => {
            if let Some(pending) = &view.pending_archive {
                draw_archive_modal(frame, pending, area);
            }
        }
        Modal::Help => draw_help(frame, view.help_scroll, area),
    }
}

fn draw_planner(frame: &mut Frame, view: &BoardView, area: Rect) {
    let planner = &view.planner;
    let outer = Block::default()
        .borders(Borders::ALL)
        .border_type(BorderType::Rounded)
        .title(format!(
            " New sprint · {} · describe requirements ",
            view.board_name
        ));
    let inner = outer.inner(area);
    frame.render_widget(Clear, area);
    frame.render_widget(outer, area);

    let chunks = Layout::default()
        .direction(Direction::Vertical)
        .constraints([
            Constraint::Min(5),
            Constraint::Length(3),
            Constraint::Length(1),
        ])
        .split(inner);

    let mut lines = Vec::new();
    for message in &planner.messages {
        let (prefix, prefix_style, body_style) = match message.role {
            ChatRole::User => (
                tr("You: "),
                Style::default().fg(accent()).add_modifier(Modifier::BOLD),
                Style::default(),
            ),
            ChatRole::Assistant => (
                tr("Planner: "),
                Style::default()
                    .fg(Color::Green)
                    .add_modifier(Modifier::BOLD),
                Style::default(),
            ),
            ChatRole::Info => (
                "· ",
                Style::default().fg(Color::DarkGray),
                Style::default().fg(Color::DarkGray),
            ),
            ChatRole::Error => (
                "! ",
                Style::default().fg(Color::Red),
                Style::default().fg(Color::Red),
            ),
        };
        lines.push(Line::from(vec![
            Span::styled(prefix, prefix_style),
            Span::styled(message.text.as_str(), body_style),
        ]));
        lines.push(Line::from(""));
    }

    let paragraph = Paragraph::new(lines).wrap(Wrap { trim: false });
    let width = chunks[0].width.max(1);
    let total = paragraph.line_count(width);
    let max_scroll = total
        .saturating_sub(usize::from(chunks[0].height))
        .min(usize::from(u16::MAX)) as u16;
    let offset = max_scroll.saturating_sub(planner.scroll_back);
    frame.render_widget(paragraph.scroll((offset, 0)), chunks[0]);

    let title = if planner.busy {
        Span::styled(
            format!(" {} ", tr("Message · planner is thinking…")),
            Style::default().fg(Color::Yellow),
        )
    } else {
        Span::styled(format!(" {} ", tr("Message")), Style::default())
    };
    let input_block = Block::default()
        .borders(Borders::ALL)
        .border_type(BorderType::Rounded)
        .title(title);
    let input_inner = input_block.inner(chunks[1]);
    frame.render_widget(input_block, chunks[1]);
    let input_line = Line::from(format!("> {}", planner.input));
    let cursor_width = input_line.width() as u16;
    frame.render_widget(Paragraph::new(input_line), input_inner);
    if input_inner.width > 0 {
        let cursor_x = input_inner.x + cursor_width.min(input_inner.width.saturating_sub(1));
        frame.set_cursor_position((cursor_x, input_inner.y));
    }

    frame.render_widget(
        Paragraph::new(
            "Enter send · Ctrl+G generate sprint · Ctrl+L clear · Esc close · ↑/↓ scroll",
        )
        .style(Style::default().fg(Color::DarkGray)),
        chunks[2],
    );
}

fn draw_planner_preview(frame: &mut Frame, view: &BoardView, preview: &PlannerPreview, area: Rect) {
    let popup = centered_rect(90, 82, area);
    frame.render_widget(Clear, popup);
    let block = Block::default()
        .borders(Borders::ALL)
        .border_type(BorderType::Rounded)
        .title(format!(
            " {} ",
            tr("Sprint plan preview · y create · n back")
        ));
    let inner = block.inner(popup);
    frame.render_widget(block, popup);

    let chunks = Layout::default()
        .direction(Direction::Vertical)
        .constraints([Constraint::Min(4), Constraint::Length(2)])
        .split(inner);

    let mut lines = Vec::new();
    if let Some(goal) = &preview.plan.goal {
        lines.push(Line::from(vec![
            Span::styled("Goal  ", Style::default().fg(Color::DarkGray)),
            Span::raw(goal.as_str()),
        ]));
    }
    lines.push(Line::from(format!(
        "Timebox  {} days  ·  {} items  ·  {} points",
        preview.plan.days,
        preview.plan.items.len(),
        preview.plan.total_points()
    )));
    if let Some(active) = &view.sprint {
        lines.push(Line::from(Span::styled(
            format!(
                "⚠ {} is active; close it before creating this sprint",
                active.name
            ),
            Style::default().fg(Color::Yellow),
        )));
    }
    lines.push(Line::from(""));
    for (index, item) in preview.plan.items.iter().enumerate() {
        let points = item
            .points
            .map(|points| format!("{points}pt"))
            .unwrap_or_else(|| "-".to_string());
        let reuse = item
            .existing_key
            .as_deref()
            .map(|key| format!("reuse {key}  "))
            .unwrap_or_default();
        lines.push(Line::from(vec![
            Span::styled(
                format!("{:>2}. ", index + 1),
                Style::default().fg(Color::DarkGray),
            ),
            Span::styled(
                format!("[{}] ", item.kind.as_str()),
                Style::default().fg(accent()),
            ),
            Span::styled(
                format!("P{} {points}  ", item.priority),
                Style::default().fg(Color::DarkGray),
            ),
            Span::styled(reuse, Style::default().fg(Color::Yellow)),
            Span::styled(
                if item.goal_item { "◎ " } else { "" },
                Style::default().fg(accent()),
            ),
            Span::raw(item.title.as_str()),
        ]));
    }

    let paragraph = Paragraph::new(lines)
        .wrap(Wrap { trim: false })
        .scroll((preview.scroll, 0));
    frame.render_widget(paragraph, chunks[0]);

    frame.render_widget(
        Paragraph::new(vec![
            Line::from("[y/Enter] create sprint & items    [n/Esc] back to conversation"),
            Line::from(Span::styled(
                "↑/↓ scroll",
                Style::default().fg(Color::DarkGray),
            )),
        ])
        .alignment(Alignment::Center),
        chunks[1],
    );
}

/// Sprint cycle: its date range, plus days left while it is active.
fn sprint_schedule(sprint: &Sprint) -> String {
    let dates = format!("{} → {}", sprint.starts_on, sprint.ends_on);
    if sprint.state == SprintState::Active {
        let days = sprint.days_left(ZonedDateTime::now().date()).unwrap_or(0);
        format!("{dates} · {days}d left")
    } else {
        dates
    }
}

fn draw_header(frame: &mut Frame, view: &BoardView, area: Rect) {
    let sprint_label = match view.sprint_view {
        SprintView::Sprint(id) => view
            .sprints
            .iter()
            .find(|sprint| sprint.id == id)
            .map(|sprint| {
                format!(
                    "viewing {} · {} · {}",
                    sprint.name,
                    sprint.state.as_str(),
                    sprint_schedule(sprint)
                )
            })
            .unwrap_or_else(|| format!("viewing #{id}")),
        SprintView::All => match &view.sprint {
            Some(sprint) => format!("{} · {}", sprint.name, sprint_schedule(sprint)),
            None => tr("no active sprint").to_string(),
        },
    };

    let filter = if view.filter_mode {
        format!("  ·  filter: {}_", view.filter)
    } else if !view.filter.is_empty() {
        format!("  ·  filter: {}", view.filter)
    } else {
        String::new()
    };

    // An active sprint in its last day gets a warning-coloured header.
    let viewed_sprint = match view.sprint_view {
        SprintView::Sprint(id) => view.sprints.iter().find(|sprint| sprint.id == id),
        SprintView::All => view.sprint.as_ref(),
    };
    let sprint_ending = viewed_sprint
        .filter(|sprint| sprint.state == SprintState::Active)
        .and_then(|sprint| sprint.days_left(ZonedDateTime::now().date()))
        .is_some_and(|days| days <= 1);
    let overdue = viewed_sprint
        .and_then(|sprint| crate::service::flow::days_overdue(sprint, ZonedDateTime::now().date()));
    let sprint_ending = sprint_ending || overdue.is_some();
    let sprint_label = match overdue {
        Some(days) => format!(
            "⚠ {sprint_label} · {}",
            fill("overdue {}d · X to close", &[days.to_string()])
        ),
        None if sprint_ending => format!("⚠ {sprint_label}"),
        None => sprint_label,
    };
    let sprint_style = if sprint_ending {
        Style::default()
            .fg(Color::Yellow)
            .add_modifier(Modifier::BOLD)
    } else {
        Style::default()
    };

    // Errors stand out in red so a failed action is not mistaken for the
    // normal item count.
    let status_style = if view.status_is_error {
        Style::default().fg(Color::Red).add_modifier(Modifier::BOLD)
    } else {
        Style::default()
    };
    let title = Line::from(vec![
        Span::styled(
            " Scrum ",
            Style::default()
                .fg(on_accent())
                .bg(accent())
                .add_modifier(Modifier::BOLD),
        ),
        Span::raw(format!("  {}  ·  ", view.board_name)),
        Span::styled(
            view.product_goal
                .as_deref()
                .map(|goal| format!("◆ {}  ·  ", truncate_chars(goal, 48)))
                .unwrap_or_default(),
            Style::default().fg(accent()),
        ),
        Span::styled(sprint_label, sprint_style),
        Span::raw(format!("{filter}  ·  ")),
        Span::styled(view.status.as_str(), status_style),
    ]);

    let header = Paragraph::new(title).block(Block::default().borders(Borders::ALL));
    frame.render_widget(header, area);
}

fn truncate_chars(text: &str, max: usize) -> String {
    if text.chars().count() <= max {
        text.to_string()
    } else {
        text.chars().take(max.saturating_sub(1)).collect::<String>() + "…"
    }
}

fn item_key_for_id(view: &BoardView, id: i64) -> Option<&str> {
    view.items
        .iter()
        .find(|item| item.id == id)
        .map(|item| item.key.as_str())
}

#[allow(clippy::too_many_arguments)]
fn card_lines(
    item: &Item,
    agent_status: Option<&str>,
    review: Option<&ItemReview>,
    finalize: Option<&ItemFinalize>,
    // Worker operation in flight for this item, shown before SQLite knows
    // about it (herdr may take seconds to create the tab and boot the agent).
    pending: Option<SpawnKind>,
    selected: bool,
    dim: bool,
    open_blockers: bool,
    marked: bool,
) -> Vec<Line<'static>> {
    let style = if selected {
        Style::default()
            .bg(selection_bg())
            .add_modifier(Modifier::BOLD)
    } else if dim {
        Style::default().add_modifier(Modifier::DIM)
    } else {
        Style::default()
    };
    // The arrow occupies the gutter only; the text run always starts at the
    // same column, so switching rows cannot shift the card.
    let arrow = if selected { "▸" } else { " " };
    let agent = item.agent_name.as_deref().unwrap_or("-");
    let meta = match agent_status {
        Some(status) => format!(
            "{CARD_GUTTER}{} · {} · {}:{}",
            item.points_label(),
            item.priority_label(),
            agent,
            status
        ),
        None => format!(
            "{CARD_GUTTER}{} · {} · {}",
            item.points_label(),
            item.priority_label(),
            agent
        ),
    };

    let mut title = vec![Span::styled(format!("{arrow} "), style.fg(accent()))];
    if marked {
        title.push(Span::styled("✓ ", style.fg(Color::Green)));
    }
    title.push(Span::styled(format!("{} ", item.key), style.fg(accent())));
    if open_blockers {
        title.push(Span::styled("⛓ ", style.fg(Color::Yellow)));
    }
    if item.goal_item {
        title.push(Span::styled("◎ ", style.fg(accent())));
    }
    title.push(Span::styled(item.title.clone(), style));

    let mut lines = vec![
        Line::from(title),
        Line::from(Span::styled(meta, style.fg(Color::Gray))),
    ];
    // A verdict describes the Review column, not the item forever. Once the
    // item leaves Review (changes requested, blocked, accepted, cancelled) the
    // badge is stale; the round itself stays in `item review show` history.
    if let Some(review) = review
        && item.status == Status::Review
        && review.state != ReviewState::Cancelled
    {
        let color = match review.state {
            ReviewState::Pending => Color::Yellow,
            ReviewState::Approved => Color::Green,
            ReviewState::Rejected => Color::Red,
            ReviewState::Cancelled => Color::DarkGray,
        };
        lines.push(Line::from(Span::styled(
            format!("{CARD_GUTTER}{}", tr(review.state.label())),
            style.fg(color),
        )));
    }
    if let Some(finalize) = finalize
        && finalize.state != FinalizeState::Cancelled
    {
        let color = match finalize.state {
            FinalizeState::Pending => Color::Yellow,
            FinalizeState::Completed => Color::Green,
            FinalizeState::Failed => Color::Red,
            FinalizeState::Cancelled => Color::DarkGray,
        };
        lines.push(Line::from(Span::styled(
            format!("{CARD_GUTTER}{}", tr(finalize.state.label())),
            style.fg(color),
        )));
    }
    if let Some(pending) = pending {
        // Once SQLite records the pending review/finalize round, its own badge
        // already says the same thing. Keep the optimistic line only until
        // then, so the card never shows "finalizing" twice.
        let already_shown = match pending {
            SpawnKind::Finalize => {
                finalize.is_some_and(|finalize| finalize.state == FinalizeState::Pending)
            }
            SpawnKind::Review => review.is_some_and(|review| review.state == ReviewState::Pending),
            SpawnKind::Start => false,
        };
        if !already_shown {
            lines.push(Line::from(Span::styled(
                format!("{CARD_GUTTER}{}…", pending.label()),
                style.fg(Color::Yellow),
            )));
        }
    }
    if let Some(due) = &item.due_on {
        let today = ZonedDateTime::now().date().strftime("%Y-%m-%d").to_string();
        let overdue = due.as_str() < today.as_str()
            && item.archived_at.is_none()
            && !matches!(item.status, Status::Done | Status::Cancelled);
        lines.push(Line::from(Span::styled(
            format!(
                "{CARD_GUTTER}due {due}{}",
                if overdue { " · overdue" } else { "" }
            ),
            if overdue {
                Style::default().fg(Color::Yellow)
            } else {
                Style::default().fg(Color::Gray)
            },
        )));
    }
    lines
}

fn card_height(lines: &[Line<'_>], width: u16) -> u16 {
    let count = Paragraph::new(lines.to_vec())
        .wrap(Wrap { trim: false })
        .line_count(width.max(1));
    u16::try_from(count).unwrap_or(u16::MAX)
}

/// Line offset that keeps `selected` inside a `viewport`-row window.
///
/// Cards are rendered in order; when the selected card does not fit, anchor
/// its bottom edge to the bottom of the viewport. Returns 0 when everything
/// fits or the column is empty.
fn selected_offset(cards: &[Vec<Line<'_>>], selected: usize, viewport: u16, width: u16) -> u16 {
    if cards.is_empty() || viewport == 0 {
        return 0;
    }
    let selected = selected.min(cards.len() - 1);
    let mut top = 0u16;
    for card in &cards[..selected] {
        top = top.saturating_add(card_height(card, width));
    }
    let selected_height = card_height(&cards[selected], width);
    top.saturating_add(selected_height).saturating_sub(viewport)
}

fn draw_columns(frame: &mut Frame, view: &BoardView, area: Rect) {
    let statuses = view.columns();
    let columns = Layout::default()
        .direction(Direction::Horizontal)
        .constraints(vec![
            Constraint::Ratio(1, statuses.len() as u32);
            statuses.len()
        ])
        .split(area);

    for (index, column_area) in columns.iter().enumerate() {
        let column = statuses[index];
        let items = view.items_in_column(index);
        let selected_column = index == view.selected_col;
        let border_style = if selected_column {
            Style::default().fg(accent())
        } else {
            Style::default().fg(Color::DarkGray)
        };

        let block = Block::default()
            .borders(Borders::ALL)
            .border_style(border_style)
            .title(Span::styled(
                format!(" {} ({}) ", tr(column.label()), items.len()),
                if selected_column {
                    Style::default().fg(accent()).add_modifier(Modifier::BOLD)
                } else {
                    Style::default().fg(Color::Gray)
                },
            ));
        let inner = block.inner(*column_area);

        let cards: Vec<Vec<Line<'static>>> = items
            .iter()
            .enumerate()
            .map(|(row, item)| card_lines_for(view, index, row, item))
            .collect();

        let offset = if selected_column {
            selected_offset(&cards, view.selected_row, inner.height, inner.width)
        } else {
            0
        };

        let mut lines: Vec<Line<'static>> = Vec::new();
        if cards.is_empty() {
            lines.push(Line::from(Span::styled(
                format!("  {}", tr("empty")),
                Style::default().fg(Color::DarkGray),
            )));
        }
        for card in cards {
            lines.extend(card);
        }

        // `trim: false` keeps the reserved gutter: trimming would delete the
        // two leading spaces on unselected rows and reintroduce the jitter.
        let paragraph = Paragraph::new(lines)
            .block(block)
            .wrap(Wrap { trim: false })
            .scroll((offset, 0));
        frame.render_widget(paragraph, *column_area);
    }
}

fn card_lines_for(view: &BoardView, column: usize, row: usize, item: &Item) -> Vec<Line<'static>> {
    let selected = column == view.selected_col && row == view.selected_row;
    let agent_status = item
        .pane_id
        .as_ref()
        .and_then(|pane_id| view.agent_status.get(pane_id))
        .map(String::as_str);
    let open_blockers = view.dependencies.get(&item.id).is_some_and(|blockers| {
        blockers.iter().any(|id| {
            view.items
                .iter()
                .find(|item| item.id == *id)
                .is_some_and(|blocker| {
                    blocker.archived_at.is_none()
                        && !matches!(blocker.status, Status::Done | Status::Cancelled)
                })
        })
    });
    let mut lines = card_lines(
        item,
        agent_status,
        view.reviews.get(&item.id),
        view.finalizes.get(&item.id),
        view.pending.get(&item.key).copied(),
        selected,
        view.columns()[column].is_dim(),
        open_blockers,
        view.marked.contains(&item.key),
    );
    // Appended to the meta line so the card keeps its height.
    if view.not_ready.contains_key(&item.id)
        && let Some(meta) = lines.get_mut(1)
    {
        meta.spans.push(Span::styled(
            format!(" · ⚠ {}", tr("not ready")),
            Style::default().fg(Color::Yellow),
        ));
    }
    lines
}

/// Map a terminal cell to a (column, card row), or `None` outside the board.
///
/// The layout mirrors `draw_columns`: 3 header rows, a flexible column area,
/// 9 detail rows and a 1-row footer, with equal-width columns.
pub fn hit_test(view: &BoardView, area: Rect, x: u16, y: u16) -> Option<(usize, usize)> {
    let chunks = Layout::default()
        .direction(Direction::Vertical)
        .constraints([
            Constraint::Length(3),
            Constraint::Min(6),
            Constraint::Length(9),
            Constraint::Length(1),
        ])
        .split(area);
    let columns_area = chunks[1];
    if !contains(columns_area, x, y) {
        return None;
    }

    let statuses = view.columns();
    let columns = Layout::default()
        .direction(Direction::Horizontal)
        .constraints(vec![
            Constraint::Ratio(1, statuses.len() as u32);
            statuses.len()
        ])
        .split(columns_area);
    let column = columns.iter().position(|rect| contains(*rect, x, y))?;

    let column_area = columns[column];
    let inner = Rect::new(
        column_area.x + 1,
        column_area.y + 1,
        column_area.width.saturating_sub(2),
        column_area.height.saturating_sub(2),
    );
    if !contains(inner, x, y) {
        return None;
    }

    let items = view.items_in_column(column);
    if items.is_empty() {
        return None;
    }
    let cards: Vec<Vec<Line<'static>>> = items
        .iter()
        .enumerate()
        .map(|(row, item)| card_lines_for(view, column, row, item))
        .collect();
    let offset = if column == view.selected_col {
        selected_offset(&cards, view.selected_row, inner.height, inner.width)
    } else {
        0
    };

    let target = (y - inner.y).saturating_add(offset);
    let mut cursor = 0u16;
    for (row, card) in cards.iter().enumerate() {
        let height = card_height(card, inner.width);
        if target >= cursor && target < cursor.saturating_add(height) {
            return Some((column, row));
        }
        cursor = cursor.saturating_add(height);
    }
    None
}

fn contains(rect: Rect, x: u16, y: u16) -> bool {
    rect.contains(Position { x, y })
}

fn draw_details(frame: &mut Frame, view: &BoardView, area: Rect) {
    let mut lines = Vec::new();

    if let Some(item) = view.selected_item() {
        lines.push(Line::from(vec![
            Span::styled(
                format!("{}  ", item.key),
                Style::default().fg(accent()).add_modifier(Modifier::BOLD),
            ),
            Span::styled(
                format!(
                    "[{}]  {}  ·  {}  ·  {}",
                    item.kind.as_str(),
                    tr(item.status.label()),
                    item.priority_label(),
                    item.points_label()
                ),
                Style::default().add_modifier(Modifier::BOLD),
            ),
        ]));
        lines.push(Line::from(item.title.clone()));
        if item.archived_at.is_some() {
            lines.push(Line::from(Span::styled(
                "archived:    yes · Space + A restores",
                Style::default().fg(Color::DarkGray),
            )));
        }

        if let Some(description) = &item.description {
            lines.push(Line::from(format!("description: {description}")));
        }
        if let Some(acceptance) = &item.acceptance {
            lines.push(Line::from(format!("acceptance:  {acceptance}")));
        }
        if let Some(review) = view.reviews.get(&item.id)
            && review.state != ReviewState::Cancelled
        {
            let note = review
                .note
                .as_deref()
                .map(|note| format!(" · {note}"))
                .unwrap_or_default();
            lines.push(Line::from(format!(
                "review:      {} · {}{}",
                tr(review.state.label()),
                review.reviewer_agent,
                note
            )));
        }
        if let Some(finalize) = view.finalizes.get(&item.id)
            && finalize.state != FinalizeState::Cancelled
        {
            let note = finalize
                .note
                .as_deref()
                .map(|note| format!(" · {note}"))
                .unwrap_or_default();
            lines.push(Line::from(format!(
                "finalize:    {} · {}{}",
                tr(finalize.state.label()),
                finalize.agent,
                note
            )));
        }
        if let Some(dod) = view.dod.get(&item.id).filter(|dod| !dod.is_empty()) {
            lines.push(Line::from(format!(
                "{:<13}{}",
                format!("{}:", tr("DoD")),
                dod.summary()
            )));
            for entry in &dod.entries {
                lines.push(dod_entry_line(entry));
            }
        }
        if let Some(problems) = view.not_ready.get(&item.id) {
            lines.push(Line::from(Span::styled(
                format!("not ready:   {}", problems.join(", ")),
                Style::default().fg(Color::Yellow),
            )));
        }
        if item.goal_item {
            lines.push(Line::from(Span::styled(
                format!("goal:        ◎ {}", tr("serves the Sprint Goal")),
                Style::default().fg(accent()),
            )));
        }
        if let Some(kind) = view.pending.get(&item.key) {
            let already_shown = match kind {
                SpawnKind::Finalize => view
                    .finalizes
                    .get(&item.id)
                    .is_some_and(|finalize| finalize.state == FinalizeState::Pending),
                SpawnKind::Review => view
                    .reviews
                    .get(&item.id)
                    .is_some_and(|review| review.state == ReviewState::Pending),
                SpawnKind::Start => false,
            };
            if !already_shown {
                lines.push(Line::from(Span::styled(
                    format!("pending:     {}…", kind.label()),
                    Style::default().fg(Color::Yellow),
                )));
            }
        }
        let sprint_label = match item.sprint_id {
            Some(id) => view
                .sprints
                .iter()
                .find(|sprint| sprint.id == id)
                .map(|sprint| sprint.name.clone())
                .unwrap_or_else(|| format!("#{id}")),
            None => "backlog".to_string(),
        };
        lines.push(Line::from(format!("sprint:      {sprint_label}")));
        let mut blocked_by: Vec<&str> = view
            .dependencies
            .get(&item.id)
            .into_iter()
            .flatten()
            .filter_map(|id| item_key_for_id(view, *id))
            .collect();
        if !blocked_by.is_empty() {
            blocked_by.sort_unstable();
            lines.push(Line::from(Span::styled(
                format!("blocked by:  {}", blocked_by.join(", ")),
                Style::default().fg(Color::Yellow),
            )));
        }
        let mut blocks: Vec<&str> = view
            .dependencies
            .iter()
            .filter(|(_, blockers)| blockers.contains(&item.id))
            .filter_map(|(blocked_id, _)| item_key_for_id(view, *blocked_id))
            .collect();
        if !blocks.is_empty() {
            blocks.sort_unstable();
            lines.push(Line::from(format!("blocks:      {}", blocks.join(", "))));
        }
        if let Some(parent_id) = item.parent_id
            && let Some(parent) = view
                .items
                .iter()
                .find(|candidate| candidate.id == parent_id)
        {
            lines.push(Line::from(format!("parent:      {}", parent.key)));
        }
        let children: Vec<&str> = view
            .items
            .iter()
            .filter(|candidate| candidate.parent_id == Some(item.id))
            .map(|candidate| candidate.key.as_str())
            .collect();
        if !children.is_empty() {
            lines.push(Line::from(format!("children:    {}", children.join(", "))));
        }
        if item.workspace_id.is_some()
            || item.tab_id.is_some()
            || item.pane_id.is_some()
            || item.agent_name.is_some()
        {
            let status = item
                .pane_id
                .as_ref()
                .and_then(|pane_id| view.agent_status.get(pane_id))
                .map(String::as_str)
                .unwrap_or("-");
            lines.push(Line::from(format!(
                "link:        workspace={} tab={} pane={} agent={} ({status})",
                item.workspace_id.as_deref().unwrap_or("-"),
                item.tab_id.as_deref().unwrap_or("-"),
                item.pane_id.as_deref().unwrap_or("-"),
                item.agent_name.as_deref().unwrap_or("-"),
            )));
        }
        if !item.labels.is_empty() {
            lines.push(Line::from(format!(
                "labels:      {}",
                item.labels.join(", ")
            )));
        }
        if let Some(due) = &item.due_on {
            let today = ZonedDateTime::now().date().strftime("%Y-%m-%d").to_string();
            let overdue = due.as_str() < today.as_str()
                && item.archived_at.is_none()
                && !matches!(item.status, Status::Done | Status::Cancelled);
            lines.push(Line::from(Span::styled(
                format!(
                    "due:         {due}{}",
                    if overdue { " (overdue)" } else { "" }
                ),
                if overdue {
                    Style::default().fg(Color::Yellow)
                } else {
                    Style::default()
                },
            )));
        }
        if item.estimate_minutes.is_some() || item.spent_minutes.is_some() {
            lines.push(Line::from(format!(
                "time:        estimate {} min · spent {} min",
                item.estimate_minutes
                    .map(|minutes| minutes.to_string())
                    .unwrap_or_else(|| "-".to_string()),
                item.spent_minutes
                    .map(|minutes| minutes.to_string())
                    .unwrap_or_else(|| "-".to_string()),
            )));
        }
        if item.status == Status::Blocked {
            let by = item.blocked_by.map(|by| by.as_str()).unwrap_or("-");
            lines.push(Line::from(Span::styled(
                format!("blocked:     by {by}"),
                Style::default().fg(Color::Yellow),
            )));
        }

        let events = view.events_for_selected();
        if events.is_empty() {
            lines.push(Line::from(Span::styled(
                "events:      (none)",
                Style::default().fg(Color::DarkGray),
            )));
        } else {
            for event in events.iter().rev().take(10).rev() {
                lines.push(event_line(event));
                if let Some(note) = visible_event_note(event) {
                    for note_line in note.lines() {
                        lines.push(Line::from(Span::styled(
                            format!("    {note_line}"),
                            Style::default().fg(Color::Yellow),
                        )));
                    }
                }
            }
        }
    } else {
        lines.push(Line::from(Span::styled(
            "No item selected. Use h/l and j/k to navigate.",
            Style::default().fg(Color::DarkGray),
        )));
    }

    lines.push(Line::from(Span::styled(
        view.herdr_version.clone(),
        Style::default().fg(Color::DarkGray),
    )));

    let title = if view.details_scroll > 0 {
        format!(
            " {} · {}/{} ",
            tr("Details"),
            view.details_scroll,
            view.max_details_scroll()
        )
    } else {
        format!(" {} ", tr("Details"))
    };

    let paragraph = Paragraph::new(lines)
        .block(Block::default().borders(Borders::ALL).title(title))
        .wrap(Wrap { trim: true })
        .scroll((view.details_scroll, 0));

    frame.render_widget(paragraph, area);
}

/// Read-only full-screen-ish popup for the selected item.
///
/// It mirrors the Details panel but drops the ten-event cap, shows the
/// timestamps and wrapping long text, so Enter is the "read everything" view
/// without leaving the board. The snapshot is stable across background
/// refreshes; the reload key re-reads it in place.
fn draw_item_detail(frame: &mut Frame, view: &BoardView, detail: &ItemDetailView, area: Rect) {
    let item = &detail.item;
    let mut lines = Vec::new();

    lines.push(Line::from(vec![
        Span::styled(
            format!("{}  ", item.key),
            Style::default().fg(accent()).add_modifier(Modifier::BOLD),
        ),
        Span::styled(
            format!(
                "[{}]  {}  ·  {}  ·  {}",
                item.kind.as_str(),
                tr(item.status.label()),
                item.priority_label(),
                item.points_label()
            ),
            Style::default().add_modifier(Modifier::BOLD),
        ),
    ]));
    lines.push(Line::from(Span::styled(
        item.title.clone(),
        Style::default().add_modifier(Modifier::BOLD),
    )));

    if let Some(description) = &item.description {
        detail_section(&mut lines, "Description");
        for text_line in description.lines() {
            lines.push(Line::from(format!("  {text_line}")));
        }
    }
    if let Some(acceptance) = &item.acceptance {
        detail_section(&mut lines, "Acceptance");
        for text_line in acceptance.lines() {
            lines.push(Line::from(format!("  {text_line}")));
        }
    }

    detail_section(&mut lines, "Meta");
    let sprint_label = match item.sprint_id {
        Some(id) => view
            .sprints
            .iter()
            .find(|sprint| sprint.id == id)
            .map(|sprint| sprint.name.clone())
            .unwrap_or_else(|| format!("#{id}")),
        None => "backlog".to_string(),
    };
    lines.push(detail_field("sprint", &sprint_label));
    if !item.labels.is_empty() {
        lines.push(detail_field("labels", &item.labels.join(", ")));
    }
    if let Some(external_ref) = &item.external_ref {
        lines.push(detail_field("external_ref", external_ref));
    }
    if item.workspace_id.is_some()
        || item.tab_id.is_some()
        || item.pane_id.is_some()
        || item.agent_name.is_some()
    {
        let status = item
            .pane_id
            .as_ref()
            .and_then(|pane_id| view.agent_status.get(pane_id))
            .map(String::as_str)
            .unwrap_or("-");
        lines.push(detail_field(
            "link",
            &format!(
                "workspace={} tab={} pane={} agent={} ({status})",
                item.workspace_id.as_deref().unwrap_or("-"),
                item.tab_id.as_deref().unwrap_or("-"),
                item.pane_id.as_deref().unwrap_or("-"),
                item.agent_name.as_deref().unwrap_or("-"),
            ),
        ));
    }
    if item.status == Status::Blocked {
        let by = item.blocked_by.map(|by| by.as_str()).unwrap_or("-");
        lines.push(Line::from(vec![
            Span::styled("  blocked_by  ", Style::default().fg(Color::Gray)),
            Span::styled(format!("by {by}"), Style::default().fg(Color::Yellow)),
        ]));
    }
    lines.push(detail_field("created", &format_timestamp(&item.created_at)));
    lines.push(detail_field("updated", &format_timestamp(&item.updated_at)));
    if let Some(completed_at) = &item.completed_at {
        lines.push(detail_field("completed", &format_timestamp(completed_at)));
    }

    detail_section(&mut lines, "History");
    if detail.events.is_empty() {
        lines.push(Line::from(Span::styled(
            "  (none)",
            Style::default().fg(Color::DarkGray),
        )));
    } else {
        for event in &detail.events {
            lines.push(event_line(event));
            if let Some(note) = visible_event_note(event) {
                for note_line in note.lines() {
                    lines.push(Line::from(Span::styled(
                        format!("    {note_line}"),
                        Style::default().fg(Color::Yellow),
                    )));
                }
            }
        }
    }

    let paragraph = Paragraph::new(lines).wrap(Wrap { trim: false });
    let width = (area.width.saturating_mul(84) / 100)
        .min(area.width.saturating_sub(2))
        .max(1);
    let content_width = width.saturating_sub(2).max(1);
    let total = paragraph.line_count(content_width);
    let desired = total.saturating_add(3).max(10) as u16;
    let height = desired
        .min(area.height.saturating_sub(2))
        .min(area.height.saturating_mul(80) / 100)
        .max(6);
    let popup = centered_rect_fixed(width, height, area);
    frame.render_widget(Clear, popup);

    let block = Block::default()
        .borders(Borders::ALL)
        .border_type(BorderType::Rounded)
        .title(format!(
            " {} · {} · {} ",
            tr("Details"),
            item.key,
            tr("read-only")
        ));
    let inner = block.inner(popup);
    frame.render_widget(block, popup);

    let chunks = Layout::default()
        .direction(Direction::Vertical)
        .constraints([Constraint::Min(4), Constraint::Length(1)])
        .split(inner);

    let max_scroll = total
        .saturating_sub(usize::from(chunks[0].height))
        .min(usize::from(u16::MAX)) as u16;
    let offset = detail.scroll.min(max_scroll);
    frame.render_widget(paragraph.scroll((offset, 0)), chunks[0]);

    let footer = if max_scroll > 0 {
        format!(
            "↑/↓, j/k scroll · PgUp/PgDn · Home/End · r refresh · Esc close  ({offset}/{max_scroll})"
        )
    } else {
        "r refresh · Esc / Enter close".to_string()
    };
    frame.render_widget(
        Paragraph::new(Line::from(Span::styled(
            footer,
            Style::default().fg(Color::DarkGray),
        )))
        .alignment(Alignment::Center),
        chunks[1],
    );
}

fn detail_section(lines: &mut Vec<Line<'static>>, title: &'static str) {
    lines.push(Line::from(""));
    lines.push(Line::from(Span::styled(
        tr(title).to_string(),
        Style::default().fg(accent()).add_modifier(Modifier::BOLD),
    )));
}

/// Show stored RFC 3339 timestamps in the reader's local time zone.
fn format_timestamp(value: &str) -> String {
    value
        .parse::<Timestamp>()
        .map(|at| {
            at.to_zoned_datetime(TimeZone::system())
                .strftime("%Y-%m-%d %H:%M")
                .to_string()
        })
        .unwrap_or_else(|_| value.to_string())
}

fn detail_field(label: &'static str, value: &str) -> Line<'static> {
    Line::from(vec![
        Span::styled(
            format!("  {:<12} ", tr(label)),
            Style::default().fg(Color::Gray),
        ),
        Span::raw(value.to_string()),
    ])
}

fn event_line(event: &ItemEvent) -> Line<'static> {
    let transition = match (event.from_status, event.to_status) {
        (Some(from), Some(to)) => format!("{from} -> {to}"),
        (None, Some(to)) => format!("-> {to}"),
        (Some(from), None) => format!("{from} ->"),
        (None, None) => String::new(),
    };

    Line::from(format!("  {}  {:<14} {}", event.at, event.kind, transition))
}

// Footer hints follow the lazyssh/lazytmux convention: navigation and the
// main workflow first, utilities next, then help, with quit always last.
type Hint = (&'static str, &'static str);

const FOOTER_WIDE: &[Hint] = &[
    ("hjkl", "Navigate"),
    ("⏎", "Details"),
    ("n", "New"),
    ("m", "Move"),
    ("s", "Start"),
    ("p", "Prompt"),
    ("d", "Done"),
    ("/", "Filter"),
    ("r", "Reload"),
    ("?", "Help"),
    ("q", "Quit"),
];
const FOOTER_MID: &[Hint] = &[
    ("hjkl", "Navigate"),
    ("⏎", "Details"),
    ("n", "New"),
    ("m", "Move"),
    ("s", "Start"),
    ("d", "Done"),
    ("/", "Filter"),
    ("?", "Help"),
    ("q", "Quit"),
];
const FOOTER_SMALL: &[Hint] = &[
    ("hjkl", "Navigate"),
    ("s", "Start"),
    ("/", "Filter"),
    ("?", "Help"),
    ("q", "Quit"),
];
const FOOTER_NARROW: &[Hint] = &[("?", "Help"), ("q", "Quit")];

fn hint_line(hints: &[Hint]) -> Line<'static> {
    let mut spans = Vec::with_capacity(hints.len() * 3);
    for (index, (key, description)) in hints.iter().enumerate() {
        if index > 0 {
            spans.push(Span::styled("  • ", Style::default().fg(hint_text())));
        }
        spans.push(Span::styled(*key, Style::default().fg(hint_key())));
        spans.push(Span::styled(
            format!(" {}", tr(description)),
            Style::default().fg(hint_text()),
        ));
    }
    Line::from(spans)
}

fn draw_footer(frame: &mut Frame, area: Rect) {
    // Only the most-used keys fit in the footer; the complete, grouped list
    // lives behind `?`. Hints stay packed to the left: stretching them across
    // a wide terminal would leave huge, uneven-looking gaps.
    let hints = if area.width >= 110 {
        FOOTER_WIDE
    } else if area.width >= 98 {
        FOOTER_MID
    } else if area.width >= 56 {
        FOOTER_SMALL
    } else {
        FOOTER_NARROW
    };
    frame.render_widget(Paragraph::new(hint_line(hints)), area);
}

struct HelpSection {
    title: &'static str,
    keys: &'static [(&'static str, &'static str)],
}

const HELP_SECTIONS: &[HelpSection] = &[
    HelpSection {
        title: "Navigate",
        keys: &[
            ("h / l  ← / →", "previous / next column"),
            ("j / k  ↓ / ↑", "next / previous item"),
            ("Enter", "full details (read-only)"),
            ("J / K  PgDn / PgUp", "scroll details"),
            ("Home / End", "details top / bottom"),
            ("C", "toggle Cancelled column"),
            ("H", "toggle Archived column"),
            ("/", "filter items"),
            ("c", "clear filter"),
        ],
    },
    HelpSection {
        title: "Items",
        keys: &[
            ("n", "new item"),
            ("e", "edit item in $EDITOR"),
            ("m", "move item (or marked items)"),
            ("Space", "mark / unmark for batch actions"),
            ("A", "archive / restore marked items"),
            ("[ / ]", "move within the priority group"),
            ("s", "start Ready item as tab + agent"),
            ("v", "request an independent agent review"),
            ("p", "prompt the item's linked agent"),
            (
                "d",
                "mark Done (human confirm; runs finalize when configured)",
            ),
            ("b / u", "block (reason) / unblock (note)"),
            ("R", "rename item"),
            ("L / U", "link workspace/tab/pane/agent / unlink"),
            ("f", "focus item's agent pane"),
            ("P", "plan selected item"),
        ],
    },
    HelpSection {
        title: "Sprints & reports",
        keys: &[
            ("S", "start or plan a sprint"),
            ("E", "edit the viewed active/planned sprint"),
            ("X", "close sprint"),
            ("V", "sprint history / all items"),
            ("t", "daily standup"),
            ("B", "burndown for the active/closed sprint"),
            ("F", "cumulative flow for the active/closed sprint"),
            ("W", "swimlanes by kind/label/agent"),
            ("I", "sprint review: increment + feedback"),
            ("G", "requirements → sprint planner"),
        ],
    },
    HelpSection {
        title: "General",
        keys: &[
            ("r", "reload board"),
            ("Ctrl-Z", "undo the last single-item move"),
            ("?", "toggle this help"),
            ("q / Esc", "quit"),
            ("Ctrl-C", "quit"),
        ],
    },
    HelpSection {
        title: "Planner (G)",
        keys: &[
            ("Enter", "send message"),
            ("Ctrl-G", "generate sprint plan"),
            ("Ctrl-L", "clear conversation"),
            ("↑ / ↓  PgUp / PgDn", "scroll transcript"),
            ("Esc", "close planner"),
        ],
    },
    HelpSection {
        title: "Planner preview",
        keys: &[
            ("y / Enter", "accept plan and create sprint"),
            ("n / Esc / q", "close preview"),
            ("j / k  ↑ / ↓", "scroll"),
        ],
    },
    HelpSection {
        title: "Standup (t)",
        keys: &[
            ("j / k  ↑ / ↓", "scroll"),
            ("r", "refresh"),
            ("w", "write Markdown"),
            ("Esc / q / t", "close"),
        ],
    },
    HelpSection {
        title: "Details (Enter)",
        keys: &[
            ("j / k  ↑ / ↓", "scroll"),
            ("PgUp / PgDn", "scroll faster"),
            ("Home / End", "top / bottom"),
            ("Esc / q / Enter", "close"),
        ],
    },
    HelpSection {
        title: "Forms & pickers",
        keys: &[
            ("Tab / Shift-Tab", "next / previous field"),
            ("↑ / ↓  j / k", "choose option"),
            ("Enter / Space", "open / select / confirm"),
            ("← / →", "cycle option"),
            ("Esc", "cancel"),
        ],
    },
    HelpSection {
        title: "Filter mode (/)",
        keys: &[
            (
                "type",
                "filter by key, title, agent, label, description, ref",
            ),
            ("Backspace / Ctrl-U", "delete character / clear"),
            ("Enter / Esc", "apply / exit"),
        ],
    },
];

fn draw_help(frame: &mut Frame, scroll: u16, area: Rect) {
    const KEY_WIDTH: usize = 18;

    let mut lines = Vec::new();
    for (index, section) in HELP_SECTIONS.iter().enumerate() {
        if index > 0 {
            lines.push(Line::from(""));
        }
        lines.push(Line::from(Span::styled(
            tr(section.title),
            Style::default().fg(accent()).add_modifier(Modifier::BOLD),
        )));
        for (key, description) in section.keys {
            let gap = KEY_WIDTH.saturating_sub(key.chars().count()) + 2;
            lines.push(Line::from(vec![
                Span::raw("  "),
                Span::styled(
                    (*key).to_string(),
                    Style::default().fg(accent()).add_modifier(Modifier::BOLD),
                ),
                Span::raw(" ".repeat(gap)),
                Span::raw(tr(description).to_string()),
            ]));
        }
    }
    let total = lines.len() as u16;

    let width = (area.width.saturating_mul(84) / 100).clamp(1, 78);
    let height = total
        .saturating_add(3) // borders + key hint line
        .min(area.height.saturating_sub(2))
        .min(area.height.saturating_mul(80) / 100)
        .max(6);
    let popup = centered_rect_fixed(width, height, area);
    frame.render_widget(Clear, popup);

    let block = Block::default()
        .borders(Borders::ALL)
        .border_type(BorderType::Rounded)
        .title(format!(" {} ", tr("Help · key bindings")));
    let inner = block.inner(popup);
    frame.render_widget(block, popup);

    let chunks = Layout::default()
        .direction(Direction::Vertical)
        .constraints([Constraint::Min(1), Constraint::Length(1)])
        .split(inner);

    let max_scroll = total.saturating_sub(chunks[0].height);
    let offset = scroll.min(max_scroll);
    frame.render_widget(Paragraph::new(lines).scroll((offset, 0)), chunks[0]);

    let hint = if max_scroll > 0 {
        "↑/↓, j/k scroll · PgUp/PgDn · ? / Esc close"
    } else {
        "? / Esc close"
    };
    frame.render_widget(
        Paragraph::new(Line::from(Span::styled(
            hint,
            Style::default().fg(Color::DarkGray),
        )))
        .alignment(Alignment::Center),
        chunks[1],
    );
}

fn draw_new_item_modal(frame: &mut Frame, form: &NewItemForm, area: Rect) {
    let width = area.width.saturating_sub(8).min(100);
    let height = area.height.saturating_sub(4).min(14);
    let popup = centered_rect_fixed(width, height, area);
    let block = Block::default()
        .borders(Borders::ALL)
        .border_type(BorderType::Rounded)
        .title(format!(" {} ", tr("New item")));
    let inner = block.inner(popup);
    frame.render_widget(Clear, popup);
    frame.render_widget(block, popup);

    let chunks = Layout::default()
        .direction(Direction::Vertical)
        .constraints([Constraint::Length(9), Constraint::Length(3)])
        .split(inner);

    let rows = vec![
        form_row(
            "Title",
            text_value(form, NewItemField::Title, &form.title),
            form.field == NewItemField::Title,
        ),
        form_row(
            "Kind",
            format!("{} ▾", form.kind.as_str()),
            form.field == NewItemField::Kind,
        ),
        form_row(
            "Priority",
            format!("{} ▾", form.priority),
            form.field == NewItemField::Priority,
        ),
        form_row(
            "Sprint",
            format!("{} ▾", form.sprint.label()),
            form.field == NewItemField::Sprint,
        ),
        form_row(
            "Points",
            text_value(form, NewItemField::Points, &form.points),
            form.field == NewItemField::Points,
        ),
        form_row(
            "Labels",
            text_value(form, NewItemField::Labels, &form.labels),
            form.field == NewItemField::Labels,
        ),
        form_row(
            "Description",
            long_preview(&form.description),
            form.field == NewItemField::Description,
        ),
        form_row(
            "Acceptance",
            long_preview(&form.acceptance),
            form.field == NewItemField::Acceptance,
        ),
    ];

    let table = Table::new(rows, [Constraint::Length(13), Constraint::Min(0)])
        .header(Row::new(vec!["FIELD", "VALUE"]).style(Style::default().fg(Color::DarkGray)))
        .column_spacing(2);
    frame.render_widget(table, chunks[0]);

    let create_style = if form.field == NewItemField::Create {
        active_style()
    } else {
        Style::default().fg(Color::Gray)
    };
    let footer = Paragraph::new(vec![
        Line::from(Span::styled(tr("[ Create item ]"), create_style)),
        Line::from(Span::styled(
            tr("Tab/Shift-Tab field · Enter open/select/edit · Esc cancel"),
            Style::default().fg(Color::DarkGray),
        )),
    ])
    .alignment(Alignment::Center)
    .block(
        Block::default()
            .borders(Borders::TOP)
            .border_type(BorderType::Rounded),
    );
    frame.render_widget(footer, chunks[1]);
}

fn text_value(form: &NewItemForm, field: NewItemField, value: &str) -> String {
    if form.field == field {
        format!("{value}_")
    } else {
        value.to_string()
    }
}

fn form_row(label: &'static str, value: String, active: bool) -> Row<'static> {
    let style = if active {
        active_style()
    } else {
        Style::default()
    };
    Row::new(vec![Cell::from(tr(label).to_string()), Cell::from(value)]).style(style)
}

fn active_style() -> Style {
    Style::default()
        .fg(on_accent())
        .bg(accent())
        .add_modifier(Modifier::BOLD)
}

fn long_preview(text: &str) -> String {
    if text.trim().is_empty() {
        return "(empty — Enter to edit)".to_string();
    }

    let lines = text.lines().count();
    let first = text.lines().next().unwrap_or("");
    let mut preview = if first.chars().count() > 46 {
        format!("{}…", first.chars().take(45).collect::<String>())
    } else {
        first.to_string()
    };
    if lines > 1 {
        preview.push_str(&format!("  ({lines} lines)"));
    }
    preview
}

fn draw_dropdown(frame: &mut Frame, dropdown: &Dropdown, area: Rect) {
    if dropdown.options.is_empty() {
        return;
    }

    // The agent list is long; cap the popup and let ratatui scroll the list
    // so the selected row stays visible.
    let widest = dropdown
        .options
        .iter()
        .map(|option| option.chars().count())
        .max()
        .unwrap_or(0);
    let width = (widest as u16 + 8).clamp(24, 44).min(area.width);
    let rows = (dropdown.options.len() as u16).min(area.height.saturating_sub(4).max(3));
    let popup = centered_rect_fixed(width, rows + 2, area);
    frame.render_widget(Clear, popup);

    let items = dropdown
        .options
        .iter()
        .enumerate()
        .map(|(index, option)| {
            let cursor = index == dropdown.selected;
            let current = index == dropdown.current;
            let style = if cursor {
                active_style()
            } else if current {
                // The value the form already holds stays marked while the
                // cursor moves, so it is clear what Enter will change.
                Style::default()
                    .fg(Color::Cyan)
                    .add_modifier(Modifier::BOLD)
            } else {
                Style::default()
            };
            let pointer = if cursor { "▸ " } else { "  " };
            let check = if current { "  ✓" } else { "" };
            ListItem::new(Line::from(Span::styled(
                format!("{pointer}{option}{check}"),
                style,
            )))
        })
        .collect::<Vec<_>>();

    let list = List::new(items).block(
        Block::default()
            .borders(Borders::ALL)
            .border_type(BorderType::Rounded)
            .title(format!(" {} ", dropdown.title)),
    );
    let mut state = ListState::default().with_selected(Some(dropdown.selected));
    frame.render_stateful_widget(list, popup, &mut state);
}

fn centered_rect_fixed(width: u16, height: u16, area: Rect) -> Rect {
    let vertical = Layout::default()
        .direction(Direction::Vertical)
        .constraints([
            Constraint::Length(area.height.saturating_sub(height) / 2),
            Constraint::Length(height),
            Constraint::Min(0),
        ])
        .split(area);
    let horizontal = Layout::default()
        .direction(Direction::Horizontal)
        .constraints([
            Constraint::Length(area.width.saturating_sub(width) / 2),
            Constraint::Length(width),
            Constraint::Min(0),
        ])
        .split(vertical[1]);
    horizontal[1]
}

fn draw_archive_modal(frame: &mut Frame, pending: &PendingArchive, area: Rect) {
    let popup = centered_rect_fixed(76, 12, area);
    frame.render_widget(Clear, popup);

    // Keep the dialog predictable: long mark batches would otherwise push the
    // key hints out of a fixed-height popup.
    const SHOWN: usize = 3;
    let mut active = pending
        .active
        .iter()
        .take(SHOWN)
        .map(|(key, status)| format!("{key} ({})", status_label(*status)))
        .collect::<Vec<_>>()
        .join(", ");
    let remaining = pending.active.len().saturating_sub(SHOWN);
    if remaining > 0 {
        active.push_str(&format!(" +{remaining} more"));
    }
    let text = Paragraph::new(vec![
        Line::from(tr("Confirm archiving the marked items?")),
        Line::from(fill(
            "{} already in the flow: {}",
            &[pending.active.len().to_string(), active],
        )),
        Line::from(tr(
            "Archiving removes them from sprint stats (remaining, WIP, carryover).",
        )),
        Line::from(tr(
            "Cancel and set a final status (Done / Cancelled) instead.",
        )),
        Line::from(""),
        Line::from(tr("[y] archive   [n] cancel")),
    ])
    .wrap(Wrap { trim: false })
    .block(
        Block::default()
            .borders(Borders::ALL)
            .border_type(BorderType::Rounded)
            .title(format!(" {} ", tr("Confirm archive"))),
    );
    frame.render_widget(text, popup);
}

fn draw_done_modal(
    frame: &mut Frame,
    key: &str,
    agent_approved: bool,
    dod: Option<&DodStatus>,
    area: Rect,
) {
    let mut lines = vec![
        Line::from(if locale() == Locale::En {
            format!("Accept {key} as Done?")
        } else {
            format!("接受 {key} 为完成？")
        }),
        Line::from(tr(if agent_approved {
            "Agent review approved; verify the acceptance criteria."
        } else {
            "Agent reported completion; verify the acceptance criteria."
        })),
    ];
    if let Some(dod) = dod.filter(|dod| !dod.is_empty()) {
        lines.push(Line::from(""));
        lines.push(Line::from(Span::styled(
            format!("{} ({})", tr("Definition of Done"), dod.summary()),
            Style::default().add_modifier(Modifier::BOLD),
        )));
        for entry in &dod.entries {
            lines.push(dod_entry_line(entry));
        }
        if dod.entries.iter().any(|entry| entry.check.is_some()) {
            lines.push(Line::from(Span::styled(
                tr("checks run when you accept"),
                Style::default().fg(Color::DarkGray),
            )));
        }
    }
    lines.push(Line::from(""));
    lines.push(Line::from(tr("[y] accept   [n] cancel")));

    let height = (lines.len() as u16 + 2).min(area.height);
    let width = area.width.saturating_sub(4).min(72);
    let popup = centered_rect_fixed(width, height, area);
    frame.render_widget(Clear, popup);
    let text = Paragraph::new(lines).wrap(Wrap { trim: false }).block(
        Block::default()
            .borders(Borders::ALL)
            .title(format!(" {} ", tr("Confirm Done"))),
    );
    frame.render_widget(text, popup);
}

/// One DoD checklist row: mark, text and where the verdict came from.
fn dod_entry_line(entry: &DodEntryStatus) -> Line<'static> {
    let color = match entry.met() {
        Some(true) => Color::Green,
        Some(false) => Color::Red,
        None => Color::DarkGray,
    };
    let mut sources = Vec::new();
    if let Some(met) = entry.review {
        sources.push(if met { "review ✓" } else { "review ✗" });
    }
    if let Some(passed) = entry.check_passed {
        sources.push(if passed { "check ✓" } else { "check ✗" });
    }
    let suffix = if sources.is_empty() {
        String::new()
    } else {
        format!("  ({})", sources.join(", "))
    };
    Line::from(vec![
        Span::styled(format!("  {} ", entry.mark()), Style::default().fg(color)),
        Span::raw(entry.text.clone()),
        Span::styled(suffix, Style::default().fg(Color::DarkGray)),
    ])
}

fn draw_start_form(frame: &mut Frame, form: &StartForm, area: Rect) {
    let width = area.width.saturating_sub(40).min(70);
    let popup = centered_rect_fixed(width, 8, area);
    let block = Block::default()
        .borders(Borders::ALL)
        .border_type(BorderType::Rounded)
        .title(match form.mode {
            StartMode::Start => format!(" Start {} ", form.item_key),
            StartMode::Review => format!(" Review {} ", form.item_key),
        });
    let inner = block.inner(popup);
    frame.render_widget(Clear, popup);
    frame.render_widget(block, popup);

    let chunks = Layout::default()
        .direction(Direction::Vertical)
        .constraints([Constraint::Length(3), Constraint::Length(3)])
        .split(inner);

    let agent_value = if form.field == StartField::Agent {
        format!("{} ▾", form.agent_kind)
    } else {
        form.agent_kind.clone()
    };
    let rows = vec![
        form_row("Agent", agent_value, form.field == StartField::Agent),
        form_row(
            "Dry run",
            if form.dry_run {
                tr("yes").to_string()
            } else {
                tr("no").to_string()
            },
            form.field == StartField::DryRun,
        ),
    ];
    let table = Table::new(rows, [Constraint::Length(10), Constraint::Min(0)])
        .header(Row::new(vec!["FIELD", "VALUE"]).style(Style::default().fg(Color::DarkGray)))
        .column_spacing(2);
    frame.render_widget(table, chunks[0]);

    let button_style = if form.field == StartField::Start {
        active_style()
    } else {
        Style::default().fg(Color::Gray)
    };
    let footer = Paragraph::new(vec![
        Line::from(Span::styled(tr("[ Start ]"), button_style)),
        Line::from(Span::styled(
            tr("Tab field · Enter open/select/run · Esc cancel"),
            Style::default().fg(Color::DarkGray),
        )),
    ])
    .alignment(Alignment::Center);
    frame.render_widget(footer, chunks[1]);
}

fn draw_link_form(frame: &mut Frame, form: &LinkForm, area: Rect) {
    let width = area.width.saturating_sub(30).min(76);
    let popup = centered_rect_fixed(width, 10, area);
    let block = Block::default()
        .borders(Borders::ALL)
        .border_type(BorderType::Rounded)
        .title(format!(" {} {} ", tr("Link"), form.item_key));
    let inner = block.inner(popup);
    frame.render_widget(Clear, popup);
    frame.render_widget(block, popup);

    let chunks = Layout::default()
        .direction(Direction::Vertical)
        .constraints([Constraint::Length(4), Constraint::Length(3)])
        .split(inner);

    let rows = vec![
        form_row(
            "Workspace",
            active_text(form.field == LinkField::Workspace, &form.workspace),
            form.field == LinkField::Workspace,
        ),
        form_row(
            "Tab",
            active_text(form.field == LinkField::Tab, &form.tab),
            form.field == LinkField::Tab,
        ),
        form_row(
            "Pane",
            active_text(form.field == LinkField::Pane, &form.pane),
            form.field == LinkField::Pane,
        ),
        form_row(
            "Agent",
            active_text(form.field == LinkField::Agent, &form.agent),
            form.field == LinkField::Agent,
        ),
    ];
    let table = Table::new(rows, [Constraint::Length(12), Constraint::Min(0)])
        .header(Row::new(vec!["FIELD", "VALUE"]).style(Style::default().fg(Color::DarkGray)))
        .column_spacing(2);
    frame.render_widget(table, chunks[0]);

    let button_style = if form.field == LinkField::Link {
        active_style()
    } else {
        Style::default().fg(Color::Gray)
    };
    let footer = Paragraph::new(vec![
        Line::from(Span::styled(tr("[ Link ]"), button_style)),
        Line::from(Span::styled(
            tr("Tab cycles fields · Enter next/link · Esc cancel"),
            Style::default().fg(Color::DarkGray),
        )),
    ])
    .alignment(Alignment::Center);
    frame.render_widget(footer, chunks[1]);
}

fn draw_note_form(frame: &mut Frame, form: &NoteForm, area: Rect) {
    let (title, label) = match form.action {
        NoteAction::Block => (tr("Block"), tr("Reason")),
        NoteAction::Unblock => (tr("Unblock"), tr("Note")),
    };
    let popup = centered_rect_fixed(60, 7, area);
    frame.render_widget(Clear, popup);

    let text = Paragraph::new(vec![
        Line::from(format!("{label}:")),
        Line::from(format!("{}_", form.text)),
        Line::from(""),
        Line::from(tr("[Enter] submit   [Esc] cancel")),
    ])
    .block(
        Block::default()
            .borders(Borders::ALL)
            .border_type(BorderType::Rounded)
            .title(format!(" {title} {} ", form.item_key)),
    );
    frame.render_widget(text, popup);
}

fn draw_prompt_form(frame: &mut Frame, form: &PromptForm, area: Rect) {
    let popup = centered_rect_fixed(70, 8, area);
    frame.render_widget(Clear, popup);

    let text = Paragraph::new(vec![
        Line::from(tr("Message:")),
        Line::from(format!("{}_", form.text)),
        Line::from(""),
        Line::from(tr("[Enter] send   [Esc] cancel")),
    ])
    .block(
        Block::default()
            .borders(Borders::ALL)
            .border_type(BorderType::Rounded)
            .title(format!(" {} {} ", tr("Prompt"), form.item_key)),
    );
    frame.render_widget(text, popup);
}

fn draw_rename_form(frame: &mut Frame, form: &RenameForm, area: Rect) {
    let popup = centered_rect_fixed(60, 7, area);
    frame.render_widget(Clear, popup);

    let text = Paragraph::new(vec![
        Line::from(tr("Board name:")),
        Line::from(format!("{}_", form.text)),
        Line::from(""),
        Line::from(tr("[Enter] save   [Esc] cancel")),
    ])
    .block(
        Block::default()
            .borders(Borders::ALL)
            .border_type(BorderType::Rounded)
            .title(format!(" {} ", tr("Rename board"))),
    );
    frame.render_widget(text, popup);
}

fn draw_sprint_form(frame: &mut Frame, form: &SprintForm, area: Rect) {
    let (title, button) = match form.mode {
        SprintMode::StartNow => (tr("Start sprint"), tr("[ Start sprint ]")),
        SprintMode::PlanOnly => (tr("Plan sprint"), tr("[ Schedule sprint ]")),
    };
    let popup = centered_rect_fixed(70, 12, area);
    let block = Block::default()
        .borders(Borders::ALL)
        .border_type(BorderType::Rounded)
        .title(format!(" {title} "));
    let inner = block.inner(popup);
    frame.render_widget(Clear, popup);
    frame.render_widget(block, popup);

    let chunks = Layout::default()
        .direction(Direction::Vertical)
        .constraints([Constraint::Length(7), Constraint::Length(3)])
        .split(inner);

    let mode = match form.mode {
        SprintMode::StartNow => tr("◀ start now ▶"),
        SprintMode::PlanOnly => tr("◀ plan only ▶"),
    };
    let rows = vec![
        form_row(
            "Days",
            active_text(form.field == SprintField::Days, &form.days),
            form.field == SprintField::Days,
        ),
        form_row(
            "Goal",
            active_text(form.field == SprintField::Goal, &form.goal),
            form.field == SprintField::Goal,
        ),
        form_row("Mode", mode.to_string(), form.field == SprintField::Mode),
    ];
    let table = Table::new(rows, [Constraint::Length(10), Constraint::Min(0)])
        .header(Row::new(vec!["FIELD", "VALUE"]).style(Style::default().fg(Color::DarkGray)))
        .column_spacing(2);
    frame.render_widget(table, chunks[0]);

    let button_style = if form.field == SprintField::Start {
        active_style()
    } else {
        Style::default().fg(Color::Gray)
    };
    let footer = Paragraph::new(vec![
        Line::from(Span::styled(button, button_style)),
        Line::from(Span::styled(
            tr("Tab field · Space/←/→ toggle mode · Enter next/submit · Esc cancel"),
            Style::default().fg(Color::DarkGray),
        )),
    ])
    .alignment(Alignment::Center);
    frame.render_widget(footer, chunks[1]);
}

fn draw_sprint_edit_form(frame: &mut Frame, form: &SprintEditForm, area: Rect) {
    let popup = centered_rect_fixed(76, 12, area);
    let block = Block::default()
        .borders(Borders::ALL)
        .border_type(BorderType::Rounded)
        .title(format!(" {} ", tr("Edit sprint")));
    let inner = block.inner(popup);
    frame.render_widget(Clear, popup);
    frame.render_widget(block, popup);

    let chunks = Layout::default()
        .direction(Direction::Vertical)
        .constraints([Constraint::Length(7), Constraint::Length(3)])
        .split(inner);

    let rows = vec![
        form_row(
            "Name",
            active_text(form.field == SprintEditField::Name, &form.name),
            form.field == SprintEditField::Name,
        ),
        form_row(
            "Days",
            active_text(form.field == SprintEditField::Days, &form.days),
            form.field == SprintEditField::Days,
        ),
        form_row(
            "Goal",
            active_text(form.field == SprintEditField::Goal, &form.goal),
            form.field == SprintEditField::Goal,
        ),
    ];
    let table = Table::new(rows, [Constraint::Length(10), Constraint::Min(0)])
        .header(Row::new(vec!["FIELD", "VALUE"]).style(Style::default().fg(Color::DarkGray)))
        .column_spacing(2);
    frame.render_widget(table, chunks[0]);

    let button_style = if form.field == SprintEditField::Save {
        active_style()
    } else {
        Style::default().fg(Color::Gray)
    };
    let footer = Paragraph::new(vec![
        Line::from(Span::styled(tr("[ Save sprint ]"), button_style)),
        Line::from(Span::styled(
            tr("Tab field · Enter next/save · Esc cancel"),
            Style::default().fg(Color::DarkGray),
        )),
    ])
    .alignment(Alignment::Center);
    frame.render_widget(footer, chunks[1]);
}

fn draw_close_sprint_modal(frame: &mut Frame, preview: &CloseSprintPreview, area: Rect) {
    let mut lines = vec![
        Line::from(fill("Close {}?", std::slice::from_ref(&preview.name))),
        Line::from(fill(
            "{} done item(s) · {} points counted as velocity",
            &[
                preview.done_count.to_string(),
                preview.done_points.to_string(),
            ],
        )),
        Line::from(fill(
            "{} unfinished item(s) return to the backlog",
            &[preview.carryover_count.to_string()],
        )),
        Line::from(fill(
            "{} archived item(s) stay archived ({} points)",
            &[
                preview.archived_count.to_string(),
                preview.archived_points.to_string(),
            ],
        )),
    ];
    if let Some(goal) = &preview.goal {
        lines.push(Line::from(""));
        lines.push(Line::from(format!("{}: {goal}", tr("Sprint Goal"))));
        if preview.goal_progress.total > 0 {
            lines.push(Line::from(fill(
                "goal items: {}/{} done",
                &[
                    preview.goal_progress.done.to_string(),
                    preview.goal_progress.total.to_string(),
                ],
            )));
        }
    }
    let outcome = match preview.goal_met {
        Some(GoalOutcome::Yes) => tr("met"),
        Some(GoalOutcome::Partial) => tr("partially met"),
        Some(GoalOutcome::No) => tr("not met"),
        None => tr("not recorded"),
    };
    lines.push(Line::from(vec![
        Span::raw(format!("{}: ", tr("Goal outcome"))),
        Span::styled(
            outcome.to_string(),
            Style::default().fg(accent()).add_modifier(Modifier::BOLD),
        ),
        Span::styled(
            format!("  [g] {}", tr("change")),
            Style::default().fg(Color::DarkGray),
        ),
    ]));
    lines.push(Line::from(""));
    lines.push(Line::from(tr("[y] close sprint   [n] cancel")));

    let height = (lines.len() as u16 + 2).min(area.height);
    let popup = centered_rect_fixed(66, height, area);
    frame.render_widget(Clear, popup);
    let text = Paragraph::new(lines).wrap(Wrap { trim: false }).block(
        Block::default()
            .borders(Borders::ALL)
            .border_type(BorderType::Rounded)
            .title(format!(" {} ", tr("Close sprint"))),
    );
    frame.render_widget(text, popup);
}

fn draw_sprint_history(
    frame: &mut Frame,
    history: &SprintHistory,
    sprints: &[Sprint],
    current: SprintView,
    area: Rect,
) {
    let count = sprints.len() as u16 + 1; // "All items" + sprints
    let max_height = area.height.saturating_sub(2).max(5);
    let height = (count + 3).min(max_height);
    let popup = centered_rect_fixed(90, height, area);
    frame.render_widget(Clear, popup);

    let mut items = Vec::new();

    let all_selected = history.selected == 0;
    let all_current = current == SprintView::All;
    items.push(ListItem::new(Line::from(Span::styled(
        format!(
            "{}{}{}",
            if all_selected { "▸ " } else { "  " },
            tr("All items"),
            if all_current { "  •" } else { "" }
        ),
        if all_selected {
            active_style()
        } else {
            Style::default()
        },
    ))));

    for (index, sprint) in sprints.iter().enumerate() {
        let selected = history.selected == index + 1;
        let is_current = current == SprintView::Sprint(sprint.id);
        let velocity = sprint
            .velocity_points
            .map(|points| format!("{points} pts"))
            .unwrap_or_else(|| "-".to_string());
        let marker = if selected { "▸ " } else { "  " };
        let current_marker = if is_current { "  •" } else { "" };
        let text = format!(
            "{marker}{:<20}  {:<7}  {} → {}  {} {}{}",
            sprint.name,
            tr(sprint.state.as_str()),
            sprint.starts_on,
            sprint.ends_on,
            tr("velocity"),
            velocity,
            current_marker
        );
        items.push(ListItem::new(Line::from(Span::styled(
            text,
            if selected {
                active_style()
            } else {
                Style::default()
            },
        ))));
    }

    // `List` adjusts the state's offset so the selected row stays visible,
    // which keeps long histories navigable without manual scrolling.
    let selected = history.selected.min(items.len().saturating_sub(1));
    let mut state = ListState::default().with_selected(Some(selected));
    let list = List::new(items).block(
        Block::default()
            .borders(Borders::ALL)
            .border_type(BorderType::Rounded)
            .title(format!(
                " {} · {}/{} · {} ",
                tr("Sprint history"),
                selected + 1,
                count,
                tr("Enter view · Esc close")
            )),
    );
    frame.render_stateful_widget(list, popup, &mut state);
}

fn draw_move_picker(frame: &mut Frame, picker: &MovePicker, area: Rect) {
    let height = picker.options.len() as u16 + 2;
    let popup = centered_rect_fixed(36, height, area);
    frame.render_widget(Clear, popup);

    let items = picker
        .options
        .iter()
        .enumerate()
        .map(|(index, status)| {
            let selected = index == picker.selected;
            let style = if selected {
                active_style()
            } else {
                Style::default()
            };
            let prefix = if selected { "▸ " } else { "  " };
            ListItem::new(Line::from(Span::styled(
                format!("{prefix}{}", tr(status.label())),
                style,
            )))
        })
        .collect::<Vec<_>>();

    let list = List::new(items).block(
        Block::default()
            .borders(Borders::ALL)
            .border_type(BorderType::Rounded)
            .title(format!(
                " Move {} · from {} ",
                picker.item_key,
                tr(picker.from.label())
            )),
    );
    frame.render_widget(list, popup);
}

fn draw_batch_move_picker(frame: &mut Frame, picker: &BatchMovePicker, area: Rect) {
    let height = picker.options.len() as u16 + 2;
    let popup = centered_rect_fixed(46, height, area);
    frame.render_widget(Clear, popup);

    let items = picker
        .options
        .iter()
        .enumerate()
        .map(|(index, status)| {
            let selected = index == picker.selected;
            let style = if selected {
                active_style()
            } else {
                Style::default()
            };
            let prefix = if selected { "▸ " } else { "  " };
            ListItem::new(Line::from(Span::styled(
                format!("{prefix}{}", tr(status.label())),
                style,
            )))
        })
        .collect::<Vec<_>>();

    let list = List::new(items).block(
        Block::default()
            .borders(Borders::ALL)
            .border_type(BorderType::Rounded)
            .title(format!(
                " {} ",
                fill(
                    "Move {} marked item(s)",
                    &[picker.item_keys.len().to_string()]
                )
            )),
    );
    frame.render_widget(list, popup);
}

fn draw_unlink_modal(frame: &mut Frame, key: &str, area: Rect) {
    let popup = centered_rect_fixed(52, 7, area);
    frame.render_widget(Clear, popup);

    let text = Paragraph::new(vec![
        Line::from(fill("Unlink {}?", &[key.to_string()])),
        Line::from(tr("This clears workspace, pane and agent.")),
        Line::from(""),
        Line::from(tr("[y] unlink   [n] cancel")),
    ])
    .block(
        Block::default()
            .borders(Borders::ALL)
            .border_type(BorderType::Rounded)
            .title(format!(" {} ", tr("Unlink"))),
    );
    frame.render_widget(text, popup);
}

fn draw_burndown(frame: &mut Frame, burndown: &BurndownView, area: Rect) {
    let popup = centered_rect(90, 80, area);
    frame.render_widget(Clear, popup);
    let block = Block::default()
        .borders(Borders::ALL)
        .border_type(BorderType::Rounded)
        .title(format!(" {} · {} ", tr("Burndown"), burndown.sprint.name));
    let inner = block.inner(popup);
    frame.render_widget(block, popup);
    if inner.height < 6 {
        return;
    }

    let chunks = Layout::default()
        .direction(Direction::Vertical)
        .constraints([Constraint::Length(3), Constraint::Min(3)])
        .split(inner);

    let mut header = vec![Line::from(format!(
        "{} → {} · {}",
        burndown.sprint.starts_on, burndown.sprint.ends_on, burndown.sprint.state
    ))];
    if let Some(capacity) = burndown.sprint.capacity_points {
        header.push(Line::from(format!("{} {capacity}", tr("capacity"))));
    }
    if let Some(last) = burndown.snapshots.last() {
        header.push(Line::from(format!(
            "{} {} · {} {}",
            tr("remaining"),
            last.remaining_points,
            tr("done"),
            last.done_points
        )));
    }
    frame.render_widget(Paragraph::new(header), chunks[0]);

    if burndown.snapshots.is_empty() {
        frame.render_widget(
            Paragraph::new(Line::from(tr(
                "No snapshots recorded. Run `herdr-scrum report snapshot` while the sprint is active.",
            )))
            .block(Block::default().borders(Borders::ALL))
            .wrap(Wrap { trim: true }),
            chunks[1],
        );
        return;
    }

    // Plot against the sprint's real dates so a day without a snapshot leaves
    // a real gap instead of being squeezed out of the line.
    let range = burndown.sprint.date_range();
    let series = |value: fn(&SprintSnapshot) -> u32| -> Vec<(f64, f64)> {
        match range {
            Some((start, _)) => burndown
                .snapshots
                .iter()
                .filter_map(|snapshot| {
                    let day: Date = snapshot.day.parse().ok()?;
                    let offset = i64::from((day - start).get_days());
                    Some((offset as f64, f64::from(value(snapshot))))
                })
                .collect(),
            None => burndown
                .snapshots
                .iter()
                .enumerate()
                .map(|(index, snapshot)| (index as f64, f64::from(value(snapshot))))
                .collect(),
        }
    };
    let data = series(|snapshot| snapshot.remaining_points);
    // Scope (remaining + done): a rising line is work added mid-sprint, which
    // the remaining line alone would make look like slower delivery.
    let scope = series(|snapshot| snapshot.remaining_points + snapshot.done_points);
    let days = burndown
        .sprint
        .total_days()
        .and_then(|days| usize::try_from(days).ok())
        .unwrap_or_else(|| burndown.snapshots.len().max(1))
        .max(1);
    let max_x = (days - 1).max(1) as f64;
    let ideal_total = burndown
        .sprint
        .ideal_burndown_total(&burndown.snapshots)
        .unwrap_or(0);
    let ideal: Vec<(f64, f64)> = if ideal_total > 0 {
        vec![(0.0, f64::from(ideal_total)), (max_x, 0.0)]
    } else {
        Vec::new()
    };
    let max_y = f64::from(
        burndown
            .snapshots
            .iter()
            .map(|snapshot| snapshot.remaining_points + snapshot.done_points)
            .max()
            .unwrap_or(0)
            .max(ideal_total)
            .max(1),
    );
    let x_labels: Vec<Line<'static>> = match range {
        Some((start, _)) => {
            // One slot per day keeps every label aligned with its date; long
            // sprints thin the labels out but keep the empty slots.
            let step = days.div_ceil(14);
            let mut labels = vec![Line::from(""); days];
            for snapshot in &burndown.snapshots {
                if let Ok(day) = snapshot.day.parse::<Date>() {
                    let offset = i64::from((day - start).get_days());
                    if offset >= 0 {
                        let index = offset as usize;
                        if index < labels.len() && index.is_multiple_of(step) {
                            labels[index] = Line::from(short_day(&snapshot.day).to_string());
                        }
                    }
                }
            }
            labels
        }
        None => burndown
            .snapshots
            .iter()
            .map(|snapshot| Line::from(short_day(&snapshot.day).to_string()))
            .collect(),
    };

    let mut datasets = Vec::new();
    if !ideal.is_empty() {
        datasets.push(
            Dataset::default()
                .name(tr("ideal"))
                .marker(Marker::Braille)
                .graph_type(GraphType::Line)
                .style(Style::default().fg(Color::DarkGray))
                .data(&ideal),
        );
    }
    datasets.push(
        Dataset::default()
            .name(tr("scope"))
            .marker(Marker::Braille)
            .graph_type(GraphType::Line)
            .style(Style::default().fg(Color::Yellow))
            .data(&scope),
    );
    datasets.push(
        Dataset::default()
            .name(tr("remaining"))
            .marker(Marker::Dot)
            .graph_type(GraphType::Line)
            .style(Style::default().fg(accent()))
            .data(&data),
    );
    datasets.push(
        Dataset::default()
            .marker(Marker::Dot)
            .graph_type(GraphType::Scatter)
            .style(Style::default().fg(accent()))
            .data(&data),
    );
    let chart = Chart::new(datasets)
        .x_axis(Axis::default().bounds([0.0, max_x]).labels(x_labels))
        .y_axis(
            Axis::default()
                .bounds([0.0, max_y])
                .labels(vec![Line::from("0"), Line::from(format!("{max_y:.0}"))]),
        )
        .block(
            Block::default()
                .borders(Borders::ALL)
                .title(tr("Remaining")),
        );
    frame.render_widget(chart, chunks[1]);
}

fn draw_cfd(frame: &mut Frame, cfd: &CfdView, area: Rect) {
    let popup = centered_rect(90, 80, area);
    frame.render_widget(Clear, popup);
    let block = Block::default()
        .borders(Borders::ALL)
        .border_type(BorderType::Rounded)
        .title(format!(" {} · {} ", tr("Cumulative flow"), cfd.sprint.name));
    let inner = block.inner(popup);
    frame.render_widget(block, popup);
    if inner.height < 6 {
        return;
    }

    let chunks = Layout::default()
        .direction(Direction::Vertical)
        .constraints([Constraint::Length(3), Constraint::Min(3)])
        .split(inner);

    let mut header = vec![Line::from(format!(
        "{} → {} · {}",
        cfd.sprint.starts_on, cfd.sprint.ends_on, cfd.sprint.state
    ))];
    if let Some(last) = cfd.points.last() {
        let total: u32 = last.counts.iter().map(|(_, count)| *count).sum();
        header.push(Line::from(format!("{} {total}", tr("Items"))));
    }
    frame.render_widget(Paragraph::new(header), chunks[0]);

    if cfd.points.is_empty() {
        frame.render_widget(
            Paragraph::new(Line::from(tr(
                "No status history yet. Items appear once they are in the sprint.",
            )))
            .block(Block::default().borders(Borders::ALL))
            .wrap(Wrap { trim: true }),
            chunks[1],
        );
        return;
    }

    let max_x = (cfd.points.len().saturating_sub(1)).max(1) as f64;
    let max_y = cfd
        .points
        .iter()
        .flat_map(|point| point.counts.iter().map(|(_, count)| *count))
        .max()
        .unwrap_or(0)
        .max(1) as f64;
    let series: Vec<Vec<(f64, f64)>> = Status::BOARD
        .iter()
        .map(|status| {
            cfd.points
                .iter()
                .enumerate()
                .map(|(index, point)| {
                    let count = point
                        .counts
                        .iter()
                        .find(|(candidate, _)| candidate == status)
                        .map(|(_, count)| *count)
                        .unwrap_or(0);
                    (index as f64, f64::from(count))
                })
                .collect()
        })
        .collect();
    let step = cfd.points.len().div_ceil(14);
    let x_labels: Vec<Line<'static>> = cfd
        .points
        .iter()
        .enumerate()
        .map(|(index, point)| {
            if index.is_multiple_of(step) {
                Line::from(short_day(&point.day).to_string())
            } else {
                Line::from("")
            }
        })
        .collect();
    let datasets = Status::BOARD
        .iter()
        .zip(&series)
        .map(|(status, data)| {
            Dataset::default()
                .name(tr(status.label()))
                .marker(Marker::Dot)
                .graph_type(GraphType::Line)
                .style(Style::default().fg(status_color(*status)))
                .data(data.as_slice())
        })
        .collect::<Vec<_>>();
    let chart = Chart::new(datasets)
        .x_axis(Axis::default().bounds([0.0, max_x]).labels(x_labels))
        .y_axis(
            Axis::default()
                .bounds([0.0, max_y])
                .labels(vec![Line::from("0"), Line::from(format!("{max_y:.0}"))]),
        )
        .block(Block::default().borders(Borders::ALL).title(tr("Items")));
    frame.render_widget(chart, chunks[1]);
}

fn draw_swimlane(frame: &mut Frame, lane: &SwimlaneView, area: Rect) {
    let popup = centered_rect(95, 85, area);
    frame.render_widget(Clear, popup);
    let block = Block::default()
        .borders(Borders::ALL)
        .border_type(BorderType::Rounded)
        .title(format!(
            " {} · {} ",
            tr("Swimlanes"),
            tr(lane.group_by.label())
        ));
    let inner = block.inner(popup);
    frame.render_widget(block, popup);
    if inner.width < 24 || inner.height < 3 {
        return;
    }

    let groups = swimlane_groups(&lane.items, lane.group_by);
    if groups.is_empty() {
        frame.render_widget(Paragraph::new(tr("No items to show.")), inner);
        return;
    }

    // Column geometry: a label column, six status columns, and `" │ "`
    // between every pair, so lanes stay aligned however long the keys are.
    let label_width = 16.min(inner.width.saturating_sub(24) as usize);
    let separators = Status::BOARD.len() * 3;
    let column_width =
        (inner.width as usize).saturating_sub(label_width + separators) / Status::BOARD.len();
    if column_width < 4 {
        frame.render_widget(Paragraph::new(tr("Swimlanes need a wider window.")), inner);
        return;
    }

    let header = format!(
        "{} │ {}",
        fit_width("", label_width),
        Status::BOARD
            .iter()
            .map(|status| fit_width(tr(status.label()), column_width))
            .collect::<Vec<_>>()
            .join(" │ ")
    );
    let rule = std::iter::once("─".repeat(label_width))
        .chain(Status::BOARD.iter().map(|_| "─".repeat(column_width)))
        .collect::<Vec<_>>()
        .join("─┼─");

    let max_rows = (inner.height as usize).saturating_sub(2) / 2;
    let mut body = Vec::new();
    for (name, buckets) in groups.iter().take(max_rows) {
        let total: usize = buckets.iter().map(Vec::len).sum();
        let mut cells = Vec::with_capacity(Status::BOARD.len());
        for bucket in buckets {
            let keys = bucket
                .iter()
                .map(|item| item.key.as_str())
                .collect::<Vec<_>>()
                .join(" ");
            cells.push(fit_width(&keys, column_width));
        }
        body.push(format!(
            "{} │ {}",
            fit_width(&format!("{name} ({total})"), label_width),
            cells.join(" │ ")
        ));
    }
    if groups.len() > max_rows && max_rows > 0 {
        body.pop();
        body.push(format!(
            "{} │ … +{} lanes",
            fit_width("…", label_width),
            groups.len() - body.len()
        ));
    }

    let mut lines = vec![
        Line::from(Span::styled(
            header,
            Style::default().add_modifier(Modifier::BOLD),
        )),
        Line::from(rule.clone()),
    ];
    for row in body {
        lines.push(Line::from(row));
        lines.push(Line::from(rule.clone()));
    }
    frame.render_widget(Paragraph::new(lines), inner);
}

/// Pad or truncate `text` to exactly `width` terminal columns.
fn fit_width(text: &str, width: usize) -> String {
    let mut out = String::new();
    let mut used = 0;
    for character in text.chars() {
        let character_width = Span::raw(character.to_string()).width();
        if used + character_width > width {
            break;
        }
        out.push(character);
        used += character_width;
    }
    out.push_str(&" ".repeat(width.saturating_sub(used)));
    out
}

fn swimlane_groups(items: &[Item], group_by: SwimlaneGroup) -> Vec<(String, Vec<Vec<&Item>>)> {
    use std::collections::BTreeMap;

    let mut grouped: BTreeMap<String, Vec<Vec<&Item>>> = BTreeMap::new();
    for item in items {
        if item.archived_at.is_some() || !Status::BOARD.contains(&item.status) {
            continue;
        }
        let keys: Vec<String> = match group_by {
            SwimlaneGroup::Kind => vec![item.kind.as_str().to_string()],
            SwimlaneGroup::Label => {
                if item.labels.is_empty() {
                    vec![tr("unlabeled").to_string()]
                } else {
                    item.labels.clone()
                }
            }
            SwimlaneGroup::Agent => vec![
                item.agent_name
                    .clone()
                    .unwrap_or_else(|| tr("unassigned").to_string()),
            ],
        };
        let status_index = Status::BOARD
            .iter()
            .position(|status| *status == item.status)
            .unwrap_or(0);
        for key in keys {
            grouped
                .entry(key)
                .or_insert_with(|| vec![Vec::new(); Status::BOARD.len()])[status_index]
                .push(item);
        }
    }
    grouped.into_iter().collect()
}

fn status_color(status: Status) -> Color {
    match status {
        Status::Backlog => Color::Gray,
        Status::Ready => Color::Cyan,
        Status::InProgress => Color::Green,
        Status::Blocked => Color::Red,
        Status::Review => Color::Yellow,
        Status::Done => Color::Blue,
        Status::Cancelled => Color::DarkGray,
    }
}

fn short_day(day: &str) -> &str {
    if day.len() >= 10 { &day[5..10] } else { day }
}

fn draw_sprint_review(frame: &mut Frame, view: &SprintReviewView, area: Rect) {
    let markdown = crate::service::increment::render_sprint_review_markdown(&view.review);
    let lines: Vec<Line<'static>> = markdown
        .lines()
        .map(|line| {
            if let Some(heading) = line.strip_prefix("## ") {
                Line::from(Span::styled(
                    heading.to_string(),
                    Style::default().fg(accent()).add_modifier(Modifier::BOLD),
                ))
            } else if line.starts_with("# ") {
                Line::from("")
            } else if line.contains("[!]") {
                Line::from(Span::styled(
                    line.to_string(),
                    Style::default().fg(Color::Red),
                ))
            } else {
                Line::from(line.replace("**", ""))
            }
        })
        .collect();

    let width = (area.width.saturating_mul(84) / 100)
        .min(area.width.saturating_sub(2))
        .max(1);
    let height = (area.height.saturating_mul(85) / 100).max(8);
    let popup = centered_rect_fixed(width, height, area);
    frame.render_widget(Clear, popup);
    let block = Block::default()
        .borders(Borders::ALL)
        .border_type(BorderType::Rounded)
        .title(format!(
            " {} · {} ",
            tr("Sprint Review"),
            view.review.sprint.name
        ));
    let inner = block.inner(popup);
    frame.render_widget(block, popup);
    let chunks = Layout::default()
        .direction(Direction::Vertical)
        .constraints([Constraint::Min(3), Constraint::Length(1)])
        .split(inner);

    let paragraph = Paragraph::new(lines).wrap(Wrap { trim: false });
    let total = paragraph.line_count(chunks[0].width.max(1));
    let max_scroll = total
        .saturating_sub(usize::from(chunks[0].height))
        .min(usize::from(u16::MAX)) as u16;
    frame.render_widget(
        paragraph.scroll((view.scroll.min(max_scroll), 0)),
        chunks[0],
    );

    let footer = match (&view.feedback_input, &view.message) {
        (Some(input), _) => Line::from(vec![
            Span::styled(
                format!("{}: ", tr("feedback")),
                Style::default().fg(accent()),
            ),
            Span::raw(format!("{input}▏")),
            Span::styled(
                format!("  {}", tr("Enter add · Esc cancel")),
                Style::default().fg(Color::DarkGray),
            ),
        ]),
        (None, Some(message)) => Line::from(Span::styled(
            message.clone(),
            Style::default().fg(Color::Yellow),
        )),
        (None, None) => Line::from(Span::styled(
            tr("a add feedback · w write docs/review · r refresh · Esc close"),
            Style::default().fg(Color::DarkGray),
        )),
    };
    frame.render_widget(Paragraph::new(footer), chunks[1]);
}

fn draw_standup(frame: &mut Frame, standup: &StandupView, area: Rect) {
    let mut lines = Vec::new();
    if let Some(goal) = &standup.report.sprint_goal {
        lines.push(Line::from(Span::styled(
            format!("{} · {}", tr("Sprint Goal progress"), goal.sprint),
            Style::default().fg(accent()).add_modifier(Modifier::BOLD),
        )));
        if let Some(text) = &goal.goal {
            lines.push(Line::from(format!("  {text}")));
        }
        lines.push(Line::from(fill(
            "  goal items: {}/{} done",
            &[goal.done.to_string(), goal.total.to_string()],
        )));
        lines.push(Line::from(""));
        if !goal.open.is_empty() {
            standup_section(&mut lines, "Open goal items", &goal.open);
        }
    }
    standup_section(&mut lines, "Yesterday", &standup.report.yesterday);
    standup_section(&mut lines, "Today", &standup.report.today);
    standup_section(&mut lines, "Blockers", &standup.report.blockers);

    let paragraph = Paragraph::new(lines).wrap(Wrap { trim: false });
    // Size the popup to the content, capped at 80% of the screen. The line
    // count uses the same width the paragraph will be rendered at, so a
    // mostly empty report does not open a mostly empty box.
    let width = (area.width.saturating_mul(84) / 100)
        .min(area.width.saturating_sub(2))
        .max(1);
    let content_width = width.saturating_sub(2).max(1);
    let total = paragraph.line_count(content_width);
    let desired = total.saturating_add(3).max(10) as u16;
    let height = desired
        .min(area.height.saturating_sub(2))
        .min(area.height.saturating_mul(80) / 100)
        .max(6);
    let popup = centered_rect_fixed(width, height, area);
    frame.render_widget(Clear, popup);

    let generated = standup
        .report
        .generated_at
        .parse::<Timestamp>()
        .map(|at| {
            at.to_zoned_datetime(TimeZone::system())
                .strftime("%Y-%m-%d %H:%M")
                .to_string()
        })
        .unwrap_or_else(|_| standup.report.generated_at.clone());
    let block = Block::default()
        .borders(Borders::ALL)
        .border_type(BorderType::Rounded)
        .title(format!(
            " {} · {} · {generated} ",
            tr("Standup"),
            tr("last 24h")
        ));
    let inner = block.inner(popup);
    frame.render_widget(block, popup);

    let chunks = Layout::default()
        .direction(Direction::Vertical)
        .constraints([Constraint::Min(4), Constraint::Length(1)])
        .split(inner);

    let max_scroll = total
        .saturating_sub(usize::from(chunks[0].height))
        .min(usize::from(u16::MAX)) as u16;
    let offset = standup.scroll.min(max_scroll);
    frame.render_widget(paragraph.scroll((offset, 0)), chunks[0]);

    let footer = match &standup.message {
        Some(message) => Line::from(Span::styled(
            message.clone(),
            Style::default().fg(Color::Yellow),
        )),
        None => Line::from(Span::styled(
            "↑/↓ scroll · r refresh · w write markdown · Esc close",
            Style::default().fg(Color::DarkGray),
        )),
    };
    frame.render_widget(
        Paragraph::new(footer).alignment(Alignment::Center),
        chunks[1],
    );
}

fn standup_section(lines: &mut Vec<Line<'static>>, title: &str, items: &[StandupItem]) {
    lines.push(Line::from(Span::styled(
        title.to_string(),
        Style::default().fg(accent()).add_modifier(Modifier::BOLD),
    )));
    if items.is_empty() {
        lines.push(Line::from(Span::styled(
            "  none",
            Style::default().fg(Color::DarkGray),
        )));
    } else {
        for item in items {
            let mut spans = vec![
                Span::styled(
                    format!("  {} ", item.key),
                    Style::default().fg(accent()).add_modifier(Modifier::BOLD),
                ),
                Span::raw(item.title.clone()),
                Span::styled(
                    format!("  — {}", tr(item.status.label())),
                    Style::default().fg(Color::Gray),
                ),
            ];
            if let Some(points) = item.points {
                spans.push(Span::styled(
                    format!(" · {points}pt"),
                    Style::default().fg(Color::Gray),
                ));
            }
            match (&item.agent, &item.agent_status) {
                (Some(agent), Some(status)) => spans.push(Span::styled(
                    format!(" · {agent}:{status}"),
                    Style::default().fg(Color::Green),
                )),
                (Some(agent), None) => spans.push(Span::styled(
                    format!(" · {agent}"),
                    Style::default().fg(Color::Green),
                )),
                _ => {}
            }
            if let Some(note) = &item.note {
                spans.push(Span::styled(
                    format!(" — {note}"),
                    Style::default().fg(Color::Yellow),
                ));
            }
            lines.push(Line::from(spans));
        }
    }
    lines.push(Line::from(""));
}

fn draw_prompt_preview(frame: &mut Frame, prompt: &str, area: Rect) {
    let popup = centered_rect(80, 82, area);
    frame.render_widget(Clear, popup);

    let text = Paragraph::new(prompt).wrap(Wrap { trim: false }).block(
        Block::default()
            .borders(Borders::ALL)
            .border_type(BorderType::Rounded)
            .title(" Dry run prompt · Esc to close "),
    );
    frame.render_widget(text, popup);
}

fn active_text(active: bool, value: &str) -> String {
    if active {
        format!("{value}_")
    } else {
        value.to_string()
    }
}

fn centered_rect(percent_x: u16, percent_y: u16, area: Rect) -> Rect {
    let vertical = Layout::default()
        .direction(Direction::Vertical)
        .constraints([
            Constraint::Percentage((100 - percent_y) / 2),
            Constraint::Percentage(percent_y),
            Constraint::Percentage((100 - percent_y) / 2),
        ])
        .split(area);
    let horizontal = Layout::default()
        .direction(Direction::Horizontal)
        .constraints([
            Constraint::Percentage((100 - percent_x) / 2),
            Constraint::Percentage(percent_x),
            Constraint::Percentage((100 - percent_x) / 2),
        ])
        .split(vertical[1]);
    horizontal[1]
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::domain::{Item, ItemEvent, ItemKind, SprintState, Status};
    use crate::tui::app::DropdownTarget;
    use ratatui::Terminal;
    use ratatui::backend::TestBackend;

    fn sample_view() -> BoardView {
        let item = Item {
            id: 1,
            board_id: 1,
            key: "S-1".to_string(),
            kind: ItemKind::Task,
            title: "render the board".to_string(),
            description: Some("M1 read-only board".to_string()),
            acceptance: None,
            status: Status::Ready,
            priority: 2,
            points: Some(3),
            sprint_id: None,
            workspace_id: None,
            pane_id: None,
            tab_id: None,
            agent_name: Some("claude".to_string()),
            blocked_by: None,
            labels: vec!["tui".to_string()],
            external_ref: None,
            created_at: "2026-12-10T00:00:00Z".to_string(),
            updated_at: "2026-12-10T00:00:00Z".to_string(),
            completed_at: None,
            archived_at: None,
            rank: 0,
            parent_id: None,
            due_on: None,
            estimate_minutes: None,
            spent_minutes: None,
            awaiting_agent_work: false,
            goal_item: false,
        };

        BoardView {
            board_name: "demo".to_string(),
            items: vec![item],
            status: "1 items".to_string(),
            herdr_version: "herdr 0.9.5".to_string(),
            ..BoardView::default()
        }
    }

    #[test]
    fn renders_empty_board_without_panicking() {
        let backend = TestBackend::new(120, 40);
        let mut terminal = Terminal::new(backend).expect("terminal");
        let view = BoardView::default();

        terminal
            .draw(|frame| draw(frame, &view))
            .expect("draw should succeed");
    }

    #[test]
    fn renders_items_without_panicking() {
        let backend = TestBackend::new(120, 40);
        let mut terminal = Terminal::new(backend).expect("terminal");
        let view = sample_view();

        terminal
            .draw(|frame| draw(frame, &view))
            .expect("draw should succeed");
    }

    fn finished_review(state: ReviewState) -> ItemReview {
        ItemReview {
            id: 1,
            item_id: 1,
            reviewer_agent: "reviewer".to_string(),
            reviewer_pane: None,
            reviewer_workspace: None,
            reviewer_tab: None,
            token: String::new(),
            base_ref: None,
            head_ref: None,
            requested_at: "2026-12-10T00:00:00Z".to_string(),
            state,
            note: Some("missing tests".to_string()),
            finished_at: Some("2026-12-10T00:05:00Z".to_string()),
            dod: Vec::new(),
        }
    }

    fn card_text(lines: &[Line<'static>]) -> String {
        lines
            .iter()
            .flat_map(|line| line.spans.iter())
            .map(|span| span.content.as_ref())
            .collect::<Vec<_>>()
            .join("")
    }

    fn pending_finalize(item_id: i64) -> ItemFinalize {
        ItemFinalize {
            id: 1,
            item_id,
            agent: "finalize-s-1".to_string(),
            pane_id: None,
            workspace_id: None,
            tab_id: None,
            token: String::new(),
            base_ref: None,
            head_ref: None,
            worktree_path: None,
            source_checkout: None,
            requested_at: "2026-12-10T00:00:00Z".to_string(),
            state: FinalizeState::Pending,
            note: None,
            finished_at: None,
            merge_commit: None,
        }
    }

    #[test]
    fn pending_badge_yields_to_the_recorded_finalize_badge() {
        let item = sample_view().items.remove(0);
        let finalize = pending_finalize(item.id);
        let lines = card_lines(
            &item,
            None,
            None,
            Some(&finalize),
            Some(SpawnKind::Finalize),
            false,
            false,
            false,
            false,
        );
        let text = card_text(&lines);
        assert!(
            text.contains("finalizing"),
            "missing finalize badge: {text}"
        );
        assert!(
            !text.contains("finalizing…"),
            "pending line duplicated the recorded badge: {text}"
        );
    }

    #[test]
    fn pending_action_renders_immediately_on_the_card() {
        let item = sample_view().items.remove(0);
        let lines = card_lines(
            &item,
            None,
            None,
            None,
            Some(SpawnKind::Finalize),
            false,
            false,
            false,
            false,
        );
        assert!(card_text(&lines).contains("finalizing…"));
    }

    #[test]
    fn a_review_badge_only_renders_while_the_item_is_in_review() {
        let mut item = sample_view().items.remove(0);
        let rejected = finished_review(ReviewState::Rejected);

        item.status = Status::Review;
        let lines = card_lines(
            &item,
            None,
            Some(&rejected),
            None,
            None,
            false,
            false,
            false,
            false,
        );
        assert!(card_text(&lines).contains("agent rejected"));

        // Requesting changes moves the item out of Review; the stale verdict
        // must not keep painting the card. `item review show` keeps the round.
        item.status = Status::InProgress;
        let lines = card_lines(
            &item,
            None,
            Some(&rejected),
            None,
            None,
            false,
            false,
            false,
            false,
        );
        assert!(!card_text(&lines).contains("agent rejected"));
    }

    /// X coordinate of `needle` in the rendered buffer, found by scanning rows.
    fn text_x(terminal: &Terminal<TestBackend>, needle: &str) -> u16 {
        let buffer = terminal.backend().buffer();
        let width = buffer.area.width as usize;
        for row in buffer.content().chunks(width) {
            let text: String = row.iter().map(|cell| cell.symbol()).collect();
            if let Some(byte_index) = text.find(needle) {
                return text[..byte_index].chars().count() as u16;
            }
        }
        panic!("{needle} was not rendered");
    }

    /// Whether `needle` appears in any buffer row in `[start_row, end_row)`.
    fn text_in_rows(
        terminal: &Terminal<TestBackend>,
        needle: &str,
        start_row: u16,
        end_row: u16,
    ) -> bool {
        let buffer = terminal.backend().buffer();
        let width = buffer.area.width as usize;
        buffer
            .content()
            .chunks(width)
            .enumerate()
            .filter(|(row, _)| {
                let row = *row as u16;
                (start_row..end_row).contains(&row)
            })
            .any(|(_, cells)| {
                let text: String = cells.iter().map(|cell| cell.symbol()).collect();
                text.contains(needle)
            })
    }

    #[test]
    fn selection_arrow_keeps_card_text_aligned() {
        let backend = TestBackend::new(120, 40);
        let mut terminal = Terminal::new(backend).expect("terminal");
        let mut view = sample_view();
        let mut second = view.items[0].clone();
        second.id = 2;
        second.key = "S-2".to_string();
        second.title = "second item".to_string();
        view.items.push(second);

        // Both keys start at the same column whether or not their row owns
        // the arrow; the gutter is reserved for every card.
        terminal
            .draw(|frame| draw(frame, &view))
            .expect("draw should succeed");
        let first_x = text_x(&terminal, "S-1");
        let second_x = text_x(&terminal, "S-2");
        assert_eq!(first_x, second_x);

        view.selected_row = 1;
        terminal
            .draw(|frame| draw(frame, &view))
            .expect("draw should succeed");
        assert_eq!(text_x(&terminal, "S-1"), first_x);
        assert_eq!(text_x(&terminal, "S-2"), second_x);
    }

    #[test]
    fn selected_offset_keeps_the_last_card_visible() {
        let cards: Vec<Vec<Line<'static>>> = (0..30)
            .map(|i| vec![Line::from(format!("item {i}")), Line::from("meta")])
            .collect();

        // 30 cards * 2 lines = 60 lines; the selected card is row 25 (lines 50-51).
        // A 20-row viewport must start at line 32 so the card's bottom is visible.
        assert_eq!(selected_offset(&cards, 25, 20, 80), 32);
        assert_eq!(selected_offset(&cards, 29, 20, 80), 40);
    }

    #[test]
    fn selected_offset_is_zero_when_everything_fits() {
        let cards: Vec<Vec<Line<'static>>> = (0..3)
            .map(|i| vec![Line::from(format!("item {i}")), Line::from("meta")])
            .collect();
        assert_eq!(selected_offset(&cards, 2, 20, 80), 0);
        assert_eq!(selected_offset(&[], 0, 20, 80), 0);
        assert_eq!(selected_offset(&cards, 1, 0, 80), 0);
    }

    #[test]
    fn long_columns_scroll_to_the_selected_card() {
        let mut view = sample_view();
        let template = view.items[0].clone();
        view.items = (1..=30)
            .map(|n| {
                let mut item = template.clone();
                item.id = n;
                item.key = format!("S-{n}");
                item.title = format!("item {n}");
                item.status = Status::Ready;
                item
            })
            .collect();
        view.selected_col = 1; // Ready is the second column
        view.selected_row = 25;

        let backend = TestBackend::new(120, 30);
        let mut terminal = Terminal::new(backend).expect("terminal");
        terminal
            .draw(|frame| draw(frame, &view))
            .expect("draw should succeed");

        // Layout: header 3 rows, columns 17 rows, details 9 rows, footer 1 row.
        // The Details panel starts at row 20 and also shows "S-26", so restrict
        // the scan to rows 3..20 to prove the card itself is visible.
        assert!(
            text_in_rows(&terminal, "S-26", 3, 20),
            "selected card must be visible inside the columns area"
        );
    }

    #[test]
    fn renders_the_key_binding_help_overlay() {
        let backend = TestBackend::new(120, 70);
        let mut terminal = Terminal::new(backend).expect("terminal");
        let mut view = sample_view();
        view.help_open = true;

        terminal
            .draw(|frame| draw(frame, &view))
            .expect("draw should succeed");
        let rendered: String = terminal
            .backend()
            .buffer()
            .content()
            .iter()
            .map(|cell| cell.symbol())
            .collect();
        assert!(rendered.contains("Help · key bindings"));
        assert!(rendered.contains("toggle this help"));
        assert!(rendered.contains("mark Done"));
        assert!(
            rendered.contains("start Ready item"),
            "help should list the start key: {rendered}"
        );
    }

    #[test]
    fn renders_item_detail_overlay_contents() {
        let backend = TestBackend::new(120, 40);
        let mut terminal = Terminal::new(backend).expect("terminal");
        let mut view = sample_view();
        view.item_detail = Some(ItemDetailView {
            item: view.items[0].clone(),
            events: vec![ItemEvent {
                id: 1,
                item_id: 1,
                at: "2026-12-10T00:01:00Z".to_string(),
                kind: "blocked".to_string(),
                from_status: Some(Status::InProgress),
                to_status: Some(Status::Blocked),
                note: Some("need API key".to_string()),
            }],
            scroll: 0,
        });

        terminal
            .draw(|frame| draw(frame, &view))
            .expect("draw should succeed");
        let contents: String = terminal
            .backend()
            .buffer()
            .content()
            .iter()
            .map(|cell| cell.symbol())
            .collect();
        assert!(contents.contains("Details · S-1 · read-only"));
        assert!(contents.contains("M1 read-only board"));
        assert!(contents.contains("need API key"));
        assert!(contents.contains("created"));
    }

    #[test]
    fn renders_cancelled_column_only_when_enabled() {
        let backend = TestBackend::new(120, 40);
        let mut terminal = Terminal::new(backend).expect("terminal");
        let mut view = sample_view();
        let mut cancelled = view.items[0].clone();
        cancelled.id = 2;
        cancelled.key = "S-2".to_string();
        cancelled.title = "dropped".to_string();
        cancelled.status = Status::Cancelled;
        view.items.push(cancelled);

        terminal
            .draw(|frame| draw(frame, &view))
            .expect("draw should succeed");
        let hidden: String = terminal
            .backend()
            .buffer()
            .content()
            .iter()
            .map(|cell| cell.symbol())
            .collect();
        assert!(!hidden.contains("dropped"));

        view.show_cancelled = true;
        terminal
            .draw(|frame| draw(frame, &view))
            .expect("draw should succeed");
        let shown: String = terminal
            .backend()
            .buffer()
            .content()
            .iter()
            .map(|cell| cell.symbol())
            .collect();
        assert!(shown.contains("Cancelled"));
        assert!(shown.contains("dropped"));
    }

    #[test]
    fn renders_archived_column_only_when_enabled() {
        let backend = TestBackend::new(120, 40);
        let mut terminal = Terminal::new(backend).expect("terminal");
        let mut view = sample_view();
        let mut archived = view.items[0].clone();
        archived.id = 3;
        archived.key = "S-3".to_string();
        archived.title = "stashed".to_string();
        archived.archived_at = Some("2026-01-01T00:00:00Z".to_string());
        view.items.push(archived);

        terminal
            .draw(|frame| draw(frame, &view))
            .expect("draw should succeed");
        let hidden: String = terminal
            .backend()
            .buffer()
            .content()
            .iter()
            .map(|cell| cell.symbol())
            .collect();
        assert!(!hidden.contains("stashed"));
        assert!(!hidden.contains("Archived"));

        view.show_archived = true;
        terminal
            .draw(|frame| draw(frame, &view))
            .expect("draw should succeed");
        let shown: String = terminal
            .backend()
            .buffer()
            .content()
            .iter()
            .map(|cell| cell.symbol())
            .collect();
        assert!(shown.contains("Archived"));
        assert!(shown.contains("stashed"));
    }

    #[test]
    fn details_show_event_notes() {
        let backend = TestBackend::new(120, 40);
        let mut terminal = Terminal::new(backend).expect("terminal");
        let mut view = sample_view();
        view.selected_col = 1; // Ready column, where the sample item lives
        view.events.insert(
            1,
            vec![ItemEvent {
                id: 1,
                item_id: 1,
                at: "2026-12-10T00:01:00Z".to_string(),
                kind: "blocked".to_string(),
                from_status: Some(Status::InProgress),
                to_status: Some(Status::Blocked),
                note: Some("need API key".to_string()),
            }],
        );

        // The sprint membership line pushes the note below the 7-row panel,
        // so scroll to the bottom before asserting it is rendered.
        view.scroll_details(10);

        terminal
            .draw(|frame| draw(frame, &view))
            .expect("draw should succeed");

        let contents: String = terminal
            .backend()
            .buffer()
            .content()
            .iter()
            .map(|cell| cell.symbol())
            .collect();
        assert!(contents.contains("need API key"));
    }

    #[test]
    fn filter_narrows_the_ready_column() {
        let mut view = sample_view();
        view.filter = "nomatch".to_string();
        assert!(view.items_in_column(1).is_empty());

        view.filter = "render".to_string();
        assert_eq!(view.items_in_column(1).len(), 1);
    }

    #[test]
    fn renders_new_item_modal_without_panicking() {
        let backend = TestBackend::new(120, 40);
        let mut terminal = Terminal::new(backend).expect("terminal");
        let mut view = sample_view();
        view.new_item = Some(NewItemForm {
            title: "new item".to_string(),
            field: NewItemField::Title,
            ..NewItemForm::default()
        });

        terminal
            .draw(|frame| draw(frame, &view))
            .expect("draw should succeed");
    }

    #[test]
    fn renders_move_picker_without_panicking() {
        let backend = TestBackend::new(120, 40);
        let mut terminal = Terminal::new(backend).expect("terminal");
        let mut view = sample_view();
        view.move_picker = Some(MovePicker {
            item_key: "S-1".to_string(),
            from: Status::Backlog,
            options: vec![Status::Ready, Status::Cancelled],
            selected: 0,
        });

        terminal
            .draw(|frame| draw(frame, &view))
            .expect("draw should succeed");
    }

    #[test]
    fn renders_start_form_without_panicking() {
        let backend = TestBackend::new(120, 40);
        let mut terminal = Terminal::new(backend).expect("terminal");
        let mut view = sample_view();
        view.start_form = Some(StartForm {
            item_key: "S-1".to_string(),
            agent_kind: "claude".to_string(),
            dry_run: true,
            field: StartField::DryRun,
            mode: StartMode::Start,
        });

        terminal
            .draw(|frame| draw(frame, &view))
            .expect("draw should succeed");
    }

    #[test]
    fn hit_test_maps_a_click_to_a_card() {
        let view = sample_view();
        let area = Rect::new(0, 0, 120, 40);
        assert_eq!(hit_test(&view, area, 25, 4), Some((1, 0)));
        assert_eq!(hit_test(&view, area, 5, 4), None, "Backlog is empty");
        assert_eq!(hit_test(&view, area, 25, 39), None, "footer is outside");
    }

    fn burndown_sprint() -> Sprint {
        Sprint {
            id: 1,
            board_id: 1,
            name: "sprint-1".to_string(),
            goal: None,
            starts_on: "2026-12-01".to_string(),
            ends_on: "2026-12-14".to_string(),
            state: SprintState::Active,
            velocity_points: None,
            created_at: "2026-12-01T00:00:00Z".to_string(),
            closed_at: None,
            requirements_path: None,
            capacity_points: Some(20),
            committed_points: None,
            goal_met: None,
            goal_note: None,
            goal_progress: None,
            cancel_reason: None,
            scope_added_points: None,
            scope_removed_points: None,
        }
    }

    #[test]
    fn renders_burndown_chart_and_empty_state() {
        let backend = TestBackend::new(120, 40);
        let mut terminal = Terminal::new(backend).expect("terminal");
        let mut view = sample_view();
        view.burndown = Some(BurndownView {
            sprint: burndown_sprint(),
            snapshots: vec![
                crate::domain::SprintSnapshot {
                    sprint_id: 1,
                    day: "2026-12-01".to_string(),
                    remaining_points: 8,
                    done_points: 0,
                },
                crate::domain::SprintSnapshot {
                    sprint_id: 1,
                    day: "2026-12-02".to_string(),
                    remaining_points: 3,
                    done_points: 5,
                },
            ],
        });
        terminal
            .draw(|frame| draw(frame, &view))
            .expect("draw should succeed");
        let contents: String = terminal
            .backend()
            .buffer()
            .content()
            .iter()
            .map(|cell| cell.symbol())
            .collect();
        assert!(
            contents.contains("Burndown · sprint-1"),
            "contents: {contents}"
        );
        assert!(contents.contains("12-02"), "contents: {contents}");
        assert!(contents.contains("ideal"), "contents: {contents}");

        view.burndown = Some(BurndownView {
            sprint: burndown_sprint(),
            snapshots: Vec::new(),
        });
        terminal
            .draw(|frame| draw(frame, &view))
            .expect("draw should succeed");
        let contents: String = terminal
            .backend()
            .buffer()
            .content()
            .iter()
            .map(|cell| cell.symbol())
            .collect();
        assert!(
            contents.contains("No snapshots recorded"),
            "contents: {contents}"
        );
    }

    #[test]
    fn renders_cfd_chart_and_empty_state() {
        let backend = TestBackend::new(120, 40);
        let mut terminal = Terminal::new(backend).expect("terminal");
        let mut view = sample_view();
        view.cfd = Some(CfdView {
            sprint: burndown_sprint(),
            points: vec![crate::domain::CfdPoint {
                day: "2026-12-01".to_string(),
                counts: vec![
                    (Status::Backlog, 2),
                    (Status::Ready, 0),
                    (Status::InProgress, 1),
                    (Status::Blocked, 0),
                    (Status::Review, 0),
                    (Status::Done, 0),
                ],
            }],
        });
        terminal
            .draw(|frame| draw(frame, &view))
            .expect("draw should succeed");
        let contents: String = terminal
            .backend()
            .buffer()
            .content()
            .iter()
            .map(|cell| cell.symbol())
            .collect();
        assert!(
            contents.contains("Cumulative flow · sprint-1"),
            "contents: {contents}"
        );
        assert!(contents.contains("12-01"), "contents: {contents}");

        view.cfd = Some(CfdView {
            sprint: burndown_sprint(),
            points: Vec::new(),
        });
        terminal
            .draw(|frame| draw(frame, &view))
            .expect("draw should succeed");
        let contents: String = terminal
            .backend()
            .buffer()
            .content()
            .iter()
            .map(|cell| cell.symbol())
            .collect();
        assert!(
            contents.contains("No status history yet"),
            "contents: {contents}"
        );
    }

    #[test]
    fn renders_swimlane_groups_and_cycles() {
        let backend = TestBackend::new(120, 40);
        let mut terminal = Terminal::new(backend).expect("terminal");
        let mut view = sample_view();
        view.swimlane = Some(SwimlaneView {
            items: view.items.clone(),
            group_by: SwimlaneGroup::Kind,
        });
        terminal
            .draw(|frame| draw(frame, &view))
            .expect("draw should succeed");
        let contents: String = terminal
            .backend()
            .buffer()
            .content()
            .iter()
            .map(|cell| cell.symbol())
            .collect();
        assert!(
            contents.contains("Swimlanes · by kind"),
            "contents: {contents}"
        );
        assert!(contents.contains("task (1)"), "contents: {contents}");
        assert!(contents.contains("S-1"), "contents: {contents}");
        assert!(contents.contains('│'), "contents: {contents}");
        assert!(contents.contains("─┼─"), "contents: {contents}");

        if let Some(lane) = view.swimlane.as_mut() {
            lane.group_by = SwimlaneGroup::Agent;
        }
        terminal
            .draw(|frame| draw(frame, &view))
            .expect("draw should succeed");
        let contents: String = terminal
            .backend()
            .buffer()
            .content()
            .iter()
            .map(|cell| cell.symbol())
            .collect();
        assert!(
            contents.contains("Swimlanes · by agent"),
            "contents: {contents}"
        );
        assert!(contents.contains("claude (1)"), "contents: {contents}");
    }

    #[test]
    fn renders_empty_swimlane() {
        let backend = TestBackend::new(120, 40);
        let mut terminal = Terminal::new(backend).expect("terminal");
        let view = BoardView {
            swimlane: Some(SwimlaneView {
                items: Vec::new(),
                group_by: SwimlaneGroup::Kind,
            }),
            ..BoardView::default()
        };
        terminal
            .draw(|frame| draw(frame, &view))
            .expect("draw should succeed");
        let contents: String = terminal
            .backend()
            .buffer()
            .content()
            .iter()
            .map(|cell| cell.symbol())
            .collect();
        assert!(
            contents.contains("No items to show"),
            "contents: {contents}"
        );
    }

    #[test]
    fn renders_batch_move_picker_and_marks() {
        let backend = TestBackend::new(120, 40);
        let mut terminal = Terminal::new(backend).expect("terminal");
        let mut view = sample_view();
        view.marked.insert(view.items[0].key.clone());
        view.batch_move = Some(BatchMovePicker {
            item_keys: vec!["S-7".to_string()],
            options: vec![Status::InProgress, Status::Cancelled],
            selected: 0,
        });

        terminal
            .draw(|frame| draw(frame, &view))
            .expect("draw should succeed");

        let contents: String = terminal
            .backend()
            .buffer()
            .content()
            .iter()
            .map(|cell| cell.symbol())
            .collect();
        assert!(
            contents.contains("Move 1 marked item(s)"),
            "contents: {contents}"
        );
        assert!(contents.contains('✓'), "contents: {contents}");
    }

    #[test]
    fn renders_a_due_date_on_the_card() {
        let backend = TestBackend::new(120, 40);
        let mut terminal = Terminal::new(backend).expect("terminal");
        let mut view = sample_view();
        view.items[0].due_on = Some("2099-01-15".to_string());

        terminal
            .draw(|frame| draw(frame, &view))
            .expect("draw should succeed");

        let contents: String = terminal
            .backend()
            .buffer()
            .content()
            .iter()
            .map(|cell| cell.symbol())
            .collect();
        assert!(contents.contains("due 2099-01-15"), "contents: {contents}");
    }

    #[test]
    fn renders_note_form_without_panicking() {
        let backend = TestBackend::new(120, 40);
        let mut terminal = Terminal::new(backend).expect("terminal");
        let mut view = sample_view();
        view.note_form = Some(NoteForm {
            item_key: "S-1".to_string(),
            action: NoteAction::Block,
            text: "waiting on API key".to_string(),
        });

        terminal
            .draw(|frame| draw(frame, &view))
            .expect("draw should succeed");
    }

    #[test]
    fn renders_prompt_form_without_panicking() {
        let backend = TestBackend::new(120, 40);
        let mut terminal = Terminal::new(backend).expect("terminal");
        let mut view = sample_view();
        view.prompt_form = Some(PromptForm {
            item_key: "S-1".to_string(),
            text: "please add tests".to_string(),
        });

        terminal
            .draw(|frame| draw(frame, &view))
            .expect("draw should succeed");

        let contents: String = terminal
            .backend()
            .buffer()
            .content()
            .iter()
            .map(|cell| cell.symbol())
            .collect();
        assert!(contents.contains("Prompt S-1"), "contents: {contents}");
        assert!(
            contents.contains("please add tests"),
            "contents: {contents}"
        );
    }

    #[test]
    fn renders_rename_form_without_panicking() {
        let backend = TestBackend::new(120, 40);
        let mut terminal = Terminal::new(backend).expect("terminal");
        let mut view = sample_view();
        view.rename_form = Some(RenameForm {
            text: "我的新项目".to_string(),
        });

        terminal
            .draw(|frame| draw(frame, &view))
            .expect("draw should succeed");

        let contents: String = terminal
            .backend()
            .buffer()
            .content()
            .iter()
            .map(|cell| cell.symbol())
            .collect();
        assert!(contents.contains("Rename board"));
        // Wide CJK glyphs leave an empty cell after each character, so
        // compare the whitespace-stripped buffer.
        let compact: String = contents.split_whitespace().collect();
        assert!(compact.contains("我的新项目"));
    }

    #[test]
    fn renders_link_form_without_panicking() {
        let backend = TestBackend::new(120, 40);
        let mut terminal = Terminal::new(backend).expect("terminal");
        let mut view = sample_view();
        view.link_form = Some(LinkForm {
            item_key: "S-1".to_string(),
            workspace: "w1".to_string(),
            tab: "w1:t2".to_string(),
            pane: "w1:p1".to_string(),
            agent: "reviewer".to_string(),
            field: LinkField::Workspace,
        });

        terminal
            .draw(|frame| draw(frame, &view))
            .expect("draw should succeed");
    }

    #[test]
    fn renders_unlink_modal_without_panicking() {
        let backend = TestBackend::new(120, 40);
        let mut terminal = Terminal::new(backend).expect("terminal");
        let mut view = sample_view();
        view.pending_unlink = Some("S-1".to_string());

        terminal
            .draw(|frame| draw(frame, &view))
            .expect("draw should succeed");
    }

    #[test]
    fn renders_prompt_preview_without_panicking() {
        let backend = TestBackend::new(120, 40);
        let mut terminal = Terminal::new(backend).expect("terminal");
        let mut view = sample_view();
        view.prompt_preview = Some("You are working on Scrum item S-1".to_string());

        terminal
            .draw(|frame| draw(frame, &view))
            .expect("draw should succeed");
    }

    #[test]
    fn renders_dropdown_without_panicking() {
        let backend = TestBackend::new(120, 40);
        let mut terminal = Terminal::new(backend).expect("terminal");
        let mut view = sample_view();
        view.new_item = Some(NewItemForm::default());
        view.dropdown = Some(Dropdown {
            target: DropdownTarget::NewItem(NewItemField::Kind),
            title: "Kind",
            options: ["story", "task", "bug", "spike", "improvement"]
                .into_iter()
                .map(str::to_string)
                .collect(),
            selected: 1,
            current: 1,
        });

        terminal
            .draw(|frame| draw(frame, &view))
            .expect("draw should succeed");
    }

    #[test]
    fn renders_agent_dropdown_and_marks_the_current_value() {
        let backend = TestBackend::new(80, 40);
        let mut terminal = Terminal::new(backend).expect("terminal");
        let mut view = sample_view();
        view.start_form = Some(StartForm {
            item_key: "S-1".to_string(),
            agent_kind: "claude".to_string(),
            dry_run: false,
            field: StartField::Agent,
            mode: StartMode::Start,
        });
        // The form holds `claude` while the cursor sits on another kind, so
        // the current value needs its own marker.
        let options: Vec<String> = crate::herdr::AGENT_KINDS
            .iter()
            .map(|kind| (*kind).to_string())
            .collect();
        let current = options.iter().position(|kind| kind == "claude").unwrap();
        let selected = options.len() - 1;
        view.dropdown = Some(Dropdown {
            target: DropdownTarget::AgentKind,
            title: "Agent",
            options,
            selected,
            current,
        });

        terminal
            .draw(|frame| draw(frame, &view))
            .expect("draw should succeed");

        let rendered: String = terminal
            .backend()
            .buffer()
            .content()
            .iter()
            .map(|cell| cell.symbol())
            .collect();
        assert!(rendered.contains("muse"), "rendered: {rendered}");
        assert!(rendered.contains("claude  ✓"), "rendered: {rendered}");
        assert!(rendered.contains("▸ muse"), "rendered: {rendered}");
    }

    #[test]
    fn renders_done_confirmation_modal_without_panicking() {
        let backend = TestBackend::new(120, 40);
        let mut terminal = Terminal::new(backend).expect("terminal");
        let mut view = sample_view();
        view.pending_done = Some("S-1".to_string());

        terminal
            .draw(|frame| draw(frame, &view))
            .expect("draw should succeed");
    }

    #[test]
    fn renders_sprint_form_without_panicking() {
        let backend = TestBackend::new(120, 40);
        let mut terminal = Terminal::new(backend).expect("terminal");
        let mut view = sample_view();
        view.sprint_form = Some(SprintForm {
            days: "14".to_string(),
            goal: "ship the sprint".to_string(),
            mode: SprintMode::StartNow,
            field: SprintField::Goal,
        });

        terminal
            .draw(|frame| draw(frame, &view))
            .expect("draw should succeed");

        let contents: String = terminal
            .backend()
            .buffer()
            .content()
            .iter()
            .map(|cell| cell.symbol())
            .collect();
        assert!(contents.contains("Start sprint"));
        assert!(contents.contains("start now"));
    }

    #[test]
    fn renders_planned_sprint_form_without_panicking() {
        let backend = TestBackend::new(120, 40);
        let mut terminal = Terminal::new(backend).expect("terminal");
        let mut view = sample_view();
        view.sprint_form = Some(SprintForm {
            days: "14".to_string(),
            goal: "next time".to_string(),
            mode: SprintMode::PlanOnly,
            field: SprintField::Mode,
        });

        terminal
            .draw(|frame| draw(frame, &view))
            .expect("draw should succeed");

        let contents: String = terminal
            .backend()
            .buffer()
            .content()
            .iter()
            .map(|cell| cell.symbol())
            .collect();
        assert!(contents.contains("Plan sprint"));
        assert!(contents.contains("plan only"));
    }

    #[test]
    fn renders_sprint_edit_form_without_panicking() {
        let backend = TestBackend::new(120, 40);
        let mut terminal = Terminal::new(backend).expect("terminal");
        let mut view = sample_view();
        view.sprint_edit_form = Some(SprintEditForm {
            sprint_id: 1,
            name: "sprint-1".to_string(),
            days: "14".to_string(),
            goal: "ship it".to_string(),
            field: SprintEditField::Save,
        });

        terminal
            .draw(|frame| draw(frame, &view))
            .expect("draw should succeed");

        let contents: String = terminal
            .backend()
            .buffer()
            .content()
            .iter()
            .map(|cell| cell.symbol())
            .collect();
        assert!(contents.contains("Edit sprint"));
        assert!(contents.contains("Save sprint"));
    }

    #[test]
    fn renders_close_sprint_modal_without_panicking() {
        let backend = TestBackend::new(120, 40);
        let mut terminal = Terminal::new(backend).expect("terminal");
        let mut view = sample_view();
        view.pending_close_sprint = Some(CloseSprintPreview {
            name: "sprint-1".to_string(),
            done_points: 5,
            done_count: 2,
            carryover_count: 1,
            archived_count: 1,
            archived_points: 3,
            goal: None,
            goal_met: None,
            goal_progress: Default::default(),
        });

        terminal
            .draw(|frame| draw(frame, &view))
            .expect("draw should succeed");

        let contents: String = terminal
            .backend()
            .buffer()
            .content()
            .iter()
            .map(|cell| cell.symbol())
            .collect();
        assert!(contents.contains("Close sprint"));
    }

    #[test]
    fn renders_archive_confirmation_modal() {
        let backend = TestBackend::new(120, 40);
        let mut terminal = Terminal::new(backend).expect("terminal");
        let mut view = sample_view();
        view.pending_archive = Some(PendingArchive {
            keys: vec!["S-1".to_string()],
            active: vec![("S-1".to_string(), Status::Review)],
        });

        terminal
            .draw(|frame| draw(frame, &view))
            .expect("draw should succeed");
        let contents: String = terminal
            .backend()
            .buffer()
            .content()
            .iter()
            .map(|cell| cell.symbol())
            .collect();
        assert!(contents.contains("Confirm archive"));
        assert!(contents.contains("Confirm archiving the marked items?"));
        assert!(contents.contains("S-1 (Review)"));
    }

    #[test]
    fn archive_confirmation_truncates_long_batches() {
        let backend = TestBackend::new(120, 40);
        let mut terminal = Terminal::new(backend).expect("terminal");
        let mut view = sample_view();
        view.pending_archive = Some(PendingArchive {
            keys: (1..=5).map(|n| format!("S-{n}")).collect(),
            active: (1..=5)
                .map(|n| (format!("S-{n}"), Status::Review))
                .collect(),
        });

        terminal
            .draw(|frame| draw(frame, &view))
            .expect("draw should succeed");
        let contents: String = terminal
            .backend()
            .buffer()
            .content()
            .iter()
            .map(|cell| cell.symbol())
            .collect();
        assert!(contents.contains("S-3 (Review)"));
        assert!(contents.contains("+2 more"));
        assert!(contents.contains("[y] archive"));
    }

    #[test]
    fn renders_sprint_history_without_panicking() {
        let backend = TestBackend::new(120, 40);
        let mut terminal = Terminal::new(backend).expect("terminal");
        let mut view = sample_view();
        view.sprints = vec![Sprint {
            id: 1,
            board_id: 1,
            name: "sprint-1".to_string(),
            goal: None,
            starts_on: "2026-12-01".to_string(),
            ends_on: "2026-12-14".to_string(),
            state: SprintState::Closed,
            velocity_points: Some(5),
            created_at: "2026-12-01T00:00:00Z".to_string(),
            closed_at: Some("2026-12-14T00:00:00Z".to_string()),
            requirements_path: None,
            capacity_points: None,
            committed_points: None,
            goal_met: None,
            goal_note: None,
            goal_progress: None,
            cancel_reason: None,
            scope_added_points: None,
            scope_removed_points: None,
        }];
        view.sprint_history = Some(SprintHistory { selected: 1 });
        view.sprint_view = SprintView::Sprint(1);

        terminal
            .draw(|frame| draw(frame, &view))
            .expect("draw should succeed");

        let contents: String = terminal
            .backend()
            .buffer()
            .content()
            .iter()
            .map(|cell| cell.symbol())
            .collect();
        assert!(contents.contains("Sprint history"));
    }

    #[test]
    fn sprint_history_scrolls_to_the_selected_row() {
        let backend = TestBackend::new(120, 40);
        let mut terminal = Terminal::new(backend).expect("terminal");
        let mut view = sample_view();
        view.sprints = (0..60)
            .map(|index| Sprint {
                id: index + 1,
                board_id: 1,
                name: format!("sprint-{index:02}"),
                goal: None,
                starts_on: "2026-12-01".to_string(),
                ends_on: "2026-12-14".to_string(),
                state: SprintState::Closed,
                velocity_points: Some(5),
                created_at: "2026-12-01T00:00:00Z".to_string(),
                closed_at: Some("2026-12-14T00:00:00Z".to_string()),
                requirements_path: None,
                capacity_points: None,
                committed_points: None,
                goal_met: None,
                goal_note: None,
                goal_progress: None,
                cancel_reason: None,
                scope_added_points: None,
                scope_removed_points: None,
            })
            .collect();
        // Entry 0 is "All items", so 60 selects the last sprint.
        view.sprint_history = Some(SprintHistory { selected: 60 });
        view.sprint_view = SprintView::Sprint(60);

        terminal
            .draw(|frame| draw(frame, &view))
            .expect("draw should succeed");

        let contents: String = terminal
            .backend()
            .buffer()
            .content()
            .iter()
            .map(|cell| cell.symbol())
            .collect();
        assert!(contents.contains("sprint-59"));
        assert!(!contents.contains("sprint-00"));
    }

    #[test]
    fn renders_the_sprint_planner_conversation() {
        let backend = TestBackend::new(120, 40);
        let mut terminal = Terminal::new(backend).expect("terminal");
        let mut view = sample_view();
        view.planner_open = true;
        view.planner.note(ChatRole::User, "Add a login page");
        view.planner.input = "next message".to_string();

        terminal
            .draw(|frame| draw(frame, &view))
            .expect("draw should succeed");

        let contents: String = terminal
            .backend()
            .buffer()
            .content()
            .iter()
            .map(|cell| cell.symbol())
            .collect();
        assert!(contents.contains("describe requirements"));
        assert!(contents.contains("Add a login page"));
        assert!(contents.contains("next message"));
        assert!(contents.contains("Ctrl+G generate sprint"));
    }

    #[test]
    fn renders_the_standup_overlay() {
        let backend = TestBackend::new(120, 40);
        let mut terminal = Terminal::new(backend).expect("terminal");
        let mut view = sample_view();
        let standup_item =
            |key: &str, title: &str, status: Status, note: Option<&str>| StandupItem {
                key: key.to_string(),
                title: title.to_string(),
                status,
                points: Some(3),
                agent: Some("claude".to_string()),
                agent_status: Some("done".to_string()),
                note: note.map(str::to_string),
            };
        view.standup = Some(StandupView {
            report: crate::service::StandupReport {
                generated_at: "2026-12-10T09:41:00Z".to_string(),
                since: "2026-12-09T09:41:00Z".to_string(),
                yesterday: vec![standup_item(
                    "S-1",
                    "reviewed yesterday",
                    Status::Review,
                    None,
                )],
                today: vec![standup_item("S-2", "working now", Status::InProgress, None)],
                blockers: vec![standup_item(
                    "S-3",
                    "stuck",
                    Status::Blocked,
                    Some("blocked by human"),
                )],
                sprint_goal: None,
            },
            scroll: 0,
            message: None,
        });

        terminal
            .draw(|frame| draw(frame, &view))
            .expect("draw should succeed");

        let contents: String = terminal
            .backend()
            .buffer()
            .content()
            .iter()
            .map(|cell| cell.symbol())
            .collect();
        assert!(contents.contains("Standup"), "contents: {contents}");
        assert!(contents.contains("Yesterday"));
        assert!(contents.contains("reviewed yesterday"));
        assert!(contents.contains("working now"));
        assert!(contents.contains("blocked by human"));
        assert!(contents.contains("w write markdown"));
    }

    #[test]
    fn renders_the_sprint_plan_preview() {
        let backend = TestBackend::new(120, 40);
        let mut terminal = Terminal::new(backend).expect("terminal");
        let mut view = sample_view();
        view.planner_open = true;
        view.planner_preview = Some(PlannerPreview {
            plan: crate::service::parse_plan(
                r#"{"goal":"ship login","days":7,"items":[{"title":"Build the form","kind":"story","priority":1,"points":3}]}"#,
                14,
            )
            .expect("plan"),
            scroll: 0,
        });

        terminal
            .draw(|frame| draw(frame, &view))
            .expect("draw should succeed");

        let contents: String = terminal
            .backend()
            .buffer()
            .content()
            .iter()
            .map(|cell| cell.symbol())
            .collect();
        assert!(contents.contains("Sprint plan preview"));
        assert!(contents.contains("ship login"));
        assert!(contents.contains("Build the form"));
        assert!(contents.contains("create sprint & items"));
    }
}
