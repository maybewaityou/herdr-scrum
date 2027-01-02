//! What herdr-scrum on another Machine says in English, in the language of the TUI.
//!
//! The Main Machine gives the reason of its answer in the words of its CLI, because it does not
//! know which language the other one shows. The board says the same there in its own language, so
//! this looks for the sentence in the table of translations. What is not in there stays as it is.

use super::i18n::{Locale, TRANSLATIONS, edited_field_label, lasted_label, locale, tr};
use crate::domain::facilitator::parse_lasted;
use crate::domain::{AgentRole, Difficulty, EditedField, Status};
use crate::tui::app::Lasted;

/// The shown name of a Machine, if it has another one than its own.
type Aliases<'a> = &'a dyn Fn(&str) -> Option<String>;

/// A template with fewer letters would fit to all kinds of texts.
const LETTERS: usize = 8;

/// The only sentence with a list of fields. In the others, the same word is something else: a
/// Machine can be called `title`.
const CHANGED_FIELDS: &str = "changed on the board in the meantime: {}";

/// `text` in the language of the TUI.
pub(super) fn translate_written(text: &str, machine: Aliases<'_>) -> String {
    let known = match locale() {
        Locale::En => None,
        Locale::Zh => lasted(text).or_else(|| sentence(text, machine)),
    };
    known.unwrap_or_else(|| text.to_string())
}

/// A duration as herdr-scrum writes it in English, such as `21m` or `4h 30m`, in the
/// language and units of the board.
fn lasted(text: &str) -> Option<String> {
    let lasted = parse_lasted(text)?;
    Some(lasted_label(Lasted::since_contact(lasted)))
}

/// The Chinese of an English sentence of herdr-scrum. The template that leaves the least open is
/// the one that it was made with.
fn sentence(text: &str, machine: Aliases<'_>) -> Option<String> {
    let letters = |template: &str| {
        let letters = template.chars().filter(|it| it.is_alphabetic());
        letters.count()
    };
    // A single word is no sentence, but it can be the name of a Machine, such as `description`.
    let sentences = TRANSLATIONS.iter().filter(|(it, _)| it.contains(' '));
    let fitting = sentences.filter_map(|(english, chinese)| {
        let letters = letters(english);
        let values = (letters >= LETTERS).then(|| values_in(text, english))??;
        Some((letters, english, chinese, values))
    });
    let (_, english, chinese, values) = fitting.max_by_key(|(letters, ..)| *letters)?;

    let places = machine_places(english);
    let mut parts = chinese.split("{}");
    let mut output = parts.next().unwrap_or_default().to_string();
    for (index, (value, part)) in values.into_iter().zip(parts).enumerate() {
        // A setting has the real name and the value that stands in the file.
        let is_of_config = output.ends_with("machines.") || output.ends_with("= \"");
        match *english {
            _ if is_of_config => output.push_str(value),
            CHANGED_FIELDS => output.push_str(&field_names(value)),
            _ if places.contains(&index) => output.push_str(&machine_name(value, machine)),
            _ => output.push_str(&shown(value, machine)),
        }
        output.push_str(part);
    }
    Some(output)
}

/// The placeholders of a sentence that are the names of Machines, by the template that it was
/// made with. In the others, the same word can be a status, a role or a difficulty: a Machine
/// can be called `ready` or `hard`.
fn machine_places(english: &str) -> &'static [usize] {
    match english {
        // Refusals and store errors, as another Machine sends them.
        "board {} can only be changed on its main machine {}" => &[1],
        "board {} can only be changed on its main machine {}; here, only the agent of {} changes that item, from its pane or its worktree" => {
            &[1]
        }
        "{} is assigned to the machine {}, so it cannot be started here" => &[1],
        "{} is assigned to the machine {}, so it cannot be started here, and its board is not shared with other machines" => {
            &[1]
        }
        "{} gets no new items: `[machines.{}] assign = false` in config.toml" => &[0],
        "{} has been away for {} and gets no new items" => &[0],
        "{} cannot be started on {}, which has been away for {}" => &[1],
        "{} cannot be started on {}, which gets no new items: `[machines.{}] assign = false` in config.toml" => {
            &[1]
        }
        "{} is {}, and {} only takes items up to {}: `[machines.{}] max_difficulty = \"{}\"` in config.toml; change the difficulty of the item or this setting, or choose another machine" => {
            &[2]
        }
        "{} cannot be started on {}, which has been offline for {}" => &[1],
        "{} cannot be started on {}: nobody has used its connection code yet" => &[1],
        "{} cannot be started on {}, which has not joined the board {}" => &[1],
        "{} has been dispatched to {}" => &[1],
        "{} has been dispatched to {}, where its agent has not started yet" => &[1],
        "{} is not worked on at {} any more: its dispatch is over" => &[1],
        "the code of {} is still on {}; its commits come here with the Completion Report" => &[1],
        "{} takes no hard items: `[machines.{}] max_difficulty = \"{}\"` in config.toml" => &[0],
        "{} takes no medium items: `[machines.{}] max_difficulty = \"{}\"` in config.toml" => &[0],
        "{} takes no medium items, which this one is by default: `[machines.{}] max_difficulty = \"{}\"` in config.toml" => {
            &[0]
        }
        "{} is being worked on at {}, so its checks run there" => &[1],
        "no machine named {} is registered with the hub; there are: {}" => &[0, 1],
        "{} has been away for {} and gets no new items; press Ctrl-O on it to say that it is back" => {
            &[0]
        }
        "{} cannot be started on {}, which has been away for {}; press {} to choose another machine, or Ctrl-O there to say that it is back" => {
            &[1]
        }
        "{} cannot be started on {}, which gets no new items: `[machines.{}] assign = false` in config.toml; press {} to choose another machine" => {
            &[1]
        }
        "{} has been dispatched to {}; take it back first (select it and press {})" => &[1],
        "{} is assigned to the machine {}, so it cannot be started here; press {} to cancel the assignment" => {
            &[1]
        }
        "{} is assigned to the machine {}, but its board is not shared; run `herdr-scrum boards share` first, or press {} to cancel the assignment" => {
            &[1]
        }
        // Warnings and notices that a move, a start or a review leaves.
        "{} is Blocked: its agent on {} is Waiting for Approval" => &[1],
        "{} is in Review again: its agent on {} has exited" => &[1],
        "In Progress has {} item(s) on {}; the WIP limit there is {}" => &[1],
        "{} has {} item(s) In Progress or on their way; the WIP limit there is {}" => &[0],
        "{} is offline; it gets the reason once it is back" => &[0],
        "{} is {} now, and {} only takes items up to {}: `[machines.{}] max_difficulty = \"{}\"` in config.toml; it cannot be started there unless you change its difficulty or this setting, or assign it to another machine" => {
            &[2]
        }
        "{}: its turn to be started; dispatched to {}" => &[1],
        // Notes in the history of an item.
        "{} on {}" => &[1],
        "on {}: {}" => &[0],
        "{} did not pick it up within two minutes" => &[0],
        "it could not be sent to {} in time" => &[0],
        "{} still lacks commits after it got them once more" => &[0],
        "the commits that {} lacks could not be packed: {}" => &[0],
        "{} does not understand it; update `herdr-scrum` there" => &[0],
        "assigned to {}" => &[0],
        "reassigned from {} to {}" => &[0, 1],
        "no longer assigned to {}" => &[0],
        "the start queue chose {}" => &[0],
        "started on {}" => &[0],
        "to {} from {} at {}" => &[0],
        "to {} from {} at {}, with the earlier work up to {}" => &[0],
        "to {} from {} at {}, with the earlier work up to {} and its uncommitted changes" => &[0],
        "to {} once more, with the commits that it lacked" => &[0],
        "taken back from {}" => &[0],
        "taken back from {}, which is away; it goes on elsewhere" => &[0],
        "taken back from {}, which has been offline for {}; it goes on elsewhere" => &[0],
        "the work from {} is on the branch {}, at {}" => &[0],
        "the work from {} is on the branch {}, at {}; what was not committed is kept at {}" => &[0],
        "the work from {} is kept at {}; the branch {} stays as it is, because it has commits that are not part of that work" => {
            &[0]
        }
        "the work from {} is kept at {}; the branch {} stays as it is: {}" => &[0],
        "from {} to {}, with the work as of {}" => &[0, 1],
        "from {} to {}, with what was committed by {}; what was not committed was too large to send and is only on {}" => {
            &[0, 1, 2, 3]
        }
        "from {} to {}; nothing of what was done on {} is saved, so that is begun anew" => {
            &[0, 1, 2]
        }
        "from {} to {}; no agent had started on {}" => &[0, 1, 2],
        "{} has reported {} for an earlier dispatch; it is kept at {}: {}" => &[0],
        "the report from {} cannot be used: {}" => &[0],
        "for {}" => &[0],
        "{} has left the board" => &[0],
        "the hub does not know {} any more" => &[0],
        "the board is not shared with {} any more" => &[0],
        "waits until {} is online" => &[0],
        "waits until {} is back" => &[0],
        "waits until {} has room" => &[0],
        "waits until {} has room, {} ahead" => &[0],
        "for {}, waits for {}" => &[0],
        // Where an item will be started or is on its way.
        "dispatched to {}" => &[0],
        "dispatched to {}: {}" => &[0],
        "starts now on {}" => &[0],
        "starts now on {}, on branch {} from {} at {}" => &[0],
        "queued to start on {} · waits for {}" => &[0],
        "queued to start on {} · waits until it is online" => &[0],
        "queued to start on {} · next once it has room" => &[0],
        "queued to start on {} · waits for room there, {} ahead" => &[0],
        "queued to start on {} · waits until it is back" => &[0],
        "queued to start · waits for the last work from {}" => &[0],
        "queued to start · goes to {} next" => &[0],
        "already queued for {} · waits for {}" => &[0],
        "already queued for {} · waits until it is online" => &[0],
        "already queued for {} · next once it has room" => &[0],
        "already queued for {} · waits for room there, {} ahead" => &[0],
        "already queued for {} · waits until it is back" => &[0],
        "already queued · waits for the last work from {}" => &[0],
        "already queued · goes to {} next" => &[0],
        "goes to {} next" => &[0],
        "waits for the last work from {}" => &[0],
        "next on {}" => &[0],
        "its agent works on {}" => &[0],
        "starting on {}" => &[0],
        "starting on {} · {}" => &[0],
        "not on its way to {} any more" => &[0],
        _ => &[],
    }
}

/// The name of a Machine in a sentence: its alias if it has one, or its own name, never a status
/// or a difficulty. Several names with a comma between them, such as those the hub knows, are
/// shown so each.
fn machine_name(value: &str, machine: Aliases<'_>) -> String {
    if let Some(shown) = machine(value) {
        return shown;
    }
    if !value.contains(", ") {
        return value.to_string();
    }
    let parts: Vec<&str> = value.split(", ").collect();
    let known: Vec<Option<String>> = parts.iter().map(|part| machine(part)).collect();
    if known.iter().all(Option::is_none) {
        return value.to_string();
    }
    let shown: Vec<String> = parts
        .iter()
        .zip(known)
        .map(|(part, known)| known.unwrap_or_else(|| (*part).to_string()))
        .collect();
    shown.join(", ")
}

/// What stands for each `{}` of `template`, if `text` can be made with it.
fn values_in<'a>(text: &'a str, template: &str) -> Option<Vec<&'a str>> {
    let mut parts = template.split("{}");
    let mut rest = text.strip_prefix(parts.next()?)?;
    let parts: Vec<&str> = parts.collect();
    let Some((last, between)) = parts.split_last() else {
        return rest.is_empty().then(Vec::new);
    };
    let mut values = Vec::with_capacity(parts.len());
    for part in between {
        // No value is empty.
        let first = rest.chars().next()?.len_utf8();
        let end = first + rest[first..].find(part)?;
        values.push(&rest[..end]);
        rest = &rest[end + part.len()..];
    }
    let value = rest.strip_suffix(last)?;
    values.push(value);
    (!value.is_empty()).then_some(values)
}

/// A value of such a sentence. It can be another one, or several.
fn shown(value: &str, machine: Aliases<'_>) -> String {
    let status = Status::ALL.into_iter();
    let status = status.map(|status| (status.as_str(), status.label()));
    let roles = AgentRole::ALL.map(|role| (role.label(), role.label()));
    let difficulties = Difficulty::ALL.map(|it| (it.as_str(), it.as_str()));
    let mut names = status.chain(roles).chain(difficulties);
    if let Some((_, label)) = names.find(|(name, label)| [name, label].contains(&&value)) {
        return tr(label).to_string();
    }
    if let Some(text) = machine(value).or_else(|| sentence(value, machine)) {
        return text;
    }
    if let Some(text) = lasted(value) {
        return text;
    }
    let lists = ["; ", ", "].into_iter().filter_map(|separator| {
        let parts: Vec<&str> = value.split(separator).collect();
        let known: Vec<_> = parts.iter().map(|part| sentence(part, machine)).collect();
        known.iter().any(Option::is_some).then(|| {
            let parts = parts.into_iter().zip(known);
            let parts = parts.map(|(part, known)| known.unwrap_or_else(|| part.to_string()));
            parts.collect::<Vec<_>>().join(separator)
        })
    });
    let list = { lists }.next();
    list.unwrap_or_else(|| value.to_string())
}

/// The names of fields in the language of the TUI, for `names` with a comma between them.
fn field_names(names: &str) -> String {
    let names = names.split(", ");
    let names = names.map(|name| match EditedField::parse(name) {
        Some(field) => edited_field_label(field),
        None => name,
    });
    names.collect::<Vec<_>>().join(tr(", "))
}

#[cfg(test)]
mod tests {
    use jiff::SignedDuration;

    use super::*;
    use crate::domain::{DomainError, Message, ensure_transition};
    use crate::service::Refusal;
    use crate::service::warnings::too_hard_by_now;
    use crate::store::StoreError;
    use crate::tui::ui::in_chinese;

    /// As the Main Machine writes it, and as the board shows it here.
    fn shown_here(english: &str) -> String {
        let alias = |name: &str| (name == "mini").then(|| "小机".to_string());
        assert_eq!(translate_written(english, &alias), english);
        in_chinese(|| translate_written(english, &alias))
    }

    fn key() -> String {
        "S-2".to_string()
    }

    /// Made from the errors themselves, so that other words there cannot be forgotten here.
    #[test]
    fn what_another_machine_refuses_is_said_in_chinese() {
        let transition = ensure_transition(Status::Ready, Status::Blocked).expect_err("refused");
        let queued = Message::new("{} ahead of it", ["2".to_string()]);
        for (error, chinese) in [
            (transition.to_string(), "工作项不能从“就绪”移到“阻塞”"),
            (
                StoreError::ItemNotBlocked(Status::InProgress).to_string(),
                "只有“阻塞”状态的工作项可以解除阻塞（现在是“进行中”）",
            ),
            (
                StoreError::AgentWaits {
                    key: key(),
                    role: AgentRole::Finalizer,
                }
                .to_string(),
                "S-2 有 Agent 在等回答（收尾 Agent），得到回答之后会自己继续；`item focus S-2` 可以跳到那里",
            ),
            (
                StoreError::UnderReview {
                    key: key(),
                    agent: "codex".to_string(),
                }
                .to_string(),
                "S-2 正由审核者 codex 审核",
            ),
            (
                StoreError::BeingMerged {
                    key: key(),
                    agent: "codex".to_string(),
                }
                .to_string(),
                "S-2 正由收尾 Agent codex 合并",
            ),
            (
                StoreError::WaitsToBeMerged {
                    key: key(),
                    standing: queued,
                }
                .to_string(),
                "S-2 已被接受，正在排队等待合并（2 ahead of it）",
            ),
            (
                StoreError::Dispatched {
                    key: key(),
                    machine: "mini".to_string(),
                }
                .to_string(),
                "S-2 已派发给机器 小机",
            ),
            (
                StoreError::ItemNotPlannable(Status::Done).to_string(),
                "“完成”状态的工作项不能移入或移出冲刺",
            ),
            (
                StoreError::RankMismatch("S-1".to_string(), key()).to_string(),
                "S-2 不能排到 S-1 旁边：状态或优先级不同",
            ),
            (
                StoreError::RankAnchorMissing(key()).to_string(),
                "同一列表里已经没有 S-2",
            ),
            (
                StoreError::ItemArchived(key()).to_string(),
                "S-2 已归档，请先恢复它",
            ),
            (
                StoreError::DependencySelf(key()).to_string(),
                "S-2 不能依赖它自己",
            ),
            (
                StoreError::DependencyCycle(key(), "S-1".to_string()).to_string(),
                "依赖会形成循环：S-2 已经依赖 S-1",
            ),
            (
                StoreError::DependencyNotFound(key(), "S-1".to_string()).to_string(),
                "S-2 没有依赖 S-1",
            ),
            (
                StoreError::ItemNotFound(key()).to_string(),
                "找不到工作项 S-2",
            ),
            (
                Refusal::OpenDependencies {
                    key: key(),
                    blockers: vec!["S-1".to_string(), "S-3".to_string()],
                }
                .to_string(),
                "S-2 依赖的 S-1, S-3 还没有完成",
            ),
            (
                Refusal::NotReady {
                    key: key(),
                    problems: vec![
                        Message::new("no description", []),
                        Message::new("{} open dependencies", ["2".to_string()]),
                    ],
                }
                .to_string(),
                "S-2 未就绪：没有描述, 2 个依赖未完成",
            ),
            (
                Refusal::ChecksRunning {
                    key: key(),
                    tab: None,
                }
                .to_string(),
                "S-2 的完成定义校验正在运行",
            ),
            (
                Refusal::ChecksRunning {
                    key: key(),
                    tab: Some("w1:t2".to_string()),
                }
                .to_string(),
                "S-2 的完成定义校验正在标签页 w1:t2 中运行",
            ),
            (
                Refusal::ChecksQueued { key: key() }.to_string(),
                "S-2 的完成定义校验还在排队",
            ),
            (
                Refusal::InAnotherSession {
                    key: key(),
                    session: "work".to_string(),
                }
                .to_string(),
                "S-2 的 Agent 在 Herdr 会话 work 里",
            ),
            (
                Refusal::DispatchStarting {
                    key: key(),
                    machine: "mini".to_string(),
                }
                .to_string(),
                "S-2 已派发给机器 小机，那里的 Agent 还没有启动",
            ),
            (
                StoreError::MachineNotRegistered {
                    name: "studio".to_string(),
                    registered: vec!["mac".to_string(), "pi".to_string()],
                }
                .to_string(),
                "同步服务上没有登记名为 studio 的机器；已登记的有：mac, pi",
            ),
            (
                Refusal::MachineAway {
                    machine: "mini".to_string(),
                    lasted: SignedDuration::from_hours(3),
                }
                .to_string(),
                "小机 已离开 3小时，不会得到新的工作项",
            ),
            (
                Refusal::MachineAway {
                    machine: "mini".to_string(),
                    lasted: SignedDuration::from_secs(20),
                }
                .to_string(),
                "小机 已离开 20秒，不会得到新的工作项",
            ),
            (
                Refusal::StartAway {
                    key: key(),
                    machine: "mini".to_string(),
                    lasted: SignedDuration::from_secs(59),
                }
                .to_string(),
                "S-2 不能在 小机 上启动：这台机器已离开 59秒",
            ),
            (
                Refusal::MachineOffline {
                    keys: vec![key()],
                    machine: "mini".to_string(),
                    lasted: SignedDuration::from_secs(0),
                }
                .to_string(),
                "S-2 不能在 小机 上启动：这台机器已离线 0秒",
            ),
            (
                Refusal::MachineOffline {
                    keys: vec![key()],
                    machine: "mini".to_string(),
                    lasted: SignedDuration::from_mins(2),
                }
                .to_string(),
                "S-2 不能在 小机 上启动：这台机器已离线 2分钟",
            ),
            (DomainError::EmptyTitle.to_string(), "标题不能为空"),
            (
                DomainError::InvalidPriority.to_string(),
                "优先级必须在 1 到 5 之间",
            ),
            (
                DomainError::InvalidPoints.to_string(),
                "点数必须在 0 到 100 之间",
            ),
            (
                DomainError::InvalidMachineName.to_string(),
                "机器名只能用小写字母、数字和连字符，长度 1 到 32",
            ),
            (
                "S-2 does not meet the Definition of Done: tests (`make test` exit 1)".to_string(),
                "S-2 不满足完成定义：tests (`make test` exit 1)",
            ),
        ] {
            assert_eq!(shown_here(&error), chinese, "{error}");
        }
    }

    /// As a refusal, and as what there is to say once the edit is saved.
    #[test]
    fn a_machine_that_only_takes_easier_items_is_said_in_chinese() {
        let hard = Some(Difficulty::Hard);
        let refused = Refusal::TooHard {
            item: key(),
            difficulty: hard,
            machine: "mini".to_string(),
            limit: Difficulty::Easy,
        };
        let warning = too_hard_by_now("S-2", hard, "mini", Difficulty::Easy);
        for (text, begins) in [
            (refused.to_string(), "S-2 的难度是困难，"),
            (warning.to_string(), "S-2 的难度现在是困难，"),
        ] {
            let chinese = shown_here(&text);
            assert!(chinese.starts_with(begins), "{chinese}");
            let limit = "超过了 小机 的难度上限（简单）：配置里写了 \
                         `[machines.mini] max_difficulty = \"easy\"`";
            assert!(chinese.contains(limit), "{chinese}");
        }
    }

    /// A setting has the name that stands in the file, and the words of Git are its own.
    #[test]
    fn what_is_not_a_sentence_of_herdr_scrum_stays_as_it_is() {
        for text in [
            "fatal: index file corrupt",
            "",
            "S-2",
            "mini",
            "no",
            "blocked",
        ] {
            assert_eq!(shown_here(text), text);
        }
        let excluded = Refusal::MachineExcluded {
            machine: "mini".to_string(),
        };
        let chinese = shown_here(&excluded.to_string());
        assert!(chinese.starts_with("不给 小机 "), "{chinese}");
        assert!(chinese.contains("[machines.mini]"), "{chinese}");
    }

    /// The fields that somebody else changed are named as the conflict dialog and the details
    /// name them.
    #[test]
    fn changed_fields_are_named_in_chinese() {
        for (fields, chinese) in [
            ("title", "看板上这期间改过：标题"),
            ("points, acceptance", "看板上这期间改过：点数、验收标准"),
        ] {
            let error = StoreError::ChangedMeanwhile(fields.to_string());
            assert_eq!(shown_here(&error.to_string()), chinese);
        }
    }

    /// Every field of one word is a possible name.
    #[test]
    fn a_machine_with_the_name_of_a_field_keeps_it() {
        let dispatched = |machine: &str| {
            let (key, machine) = (key(), machine.to_string());
            StoreError::Dispatched { key, machine }.to_string()
        };
        for field in EditedField::ALL.map(EditedField::as_str) {
            let chinese = format!("S-2 已派发给机器 {field}");
            assert_eq!(shown_here(&dispatched(field)), chinese);
        }
        let unknown = StoreError::MachineNotRegistered {
            name: "labels".to_string(),
            registered: vec!["mac".to_string(), "title".to_string()],
        };
        let chinese = "同步服务上没有登记名为 labels 的机器；已登记的有：mac, title";
        assert_eq!(shown_here(&unknown.to_string()), chinese);

        // Its alias is shown as that of any other.
        let alias = |name: &str| (name == "title").then(|| "书房".to_string());
        let shown = in_chinese(|| translate_written(&dispatched("title"), &alias));
        assert_eq!(shown, "S-2 已派发给机器 书房");
    }

    /// A Machine can carry the name of a status, a role or a difficulty. Its name stays as it is,
    /// while the same word in another placeholder is still translated.
    #[test]
    fn a_machine_with_the_name_of_a_status_or_a_difficulty_keeps_it() {
        let dispatched = |machine: &str| {
            let (key, machine) = (key(), machine.to_string());
            StoreError::Dispatched { key, machine }.to_string()
        };
        for name in [
            "ready",
            "review",
            "done",
            "hard",
            "easy",
            "medium",
            "backlog",
            "blocked",
            "cancelled",
            "in_progress",
        ] {
            let chinese = format!("S-2 已派发给机器 {name}");
            assert_eq!(shown_here(&dispatched(name)), chinese, "{name}");
        }
        // The hub knows other Machines too, and each of their names stays.
        let unknown = StoreError::MachineNotRegistered {
            name: "ready".to_string(),
            registered: vec!["hard".to_string(), "mini".to_string()],
        };
        assert_eq!(
            shown_here(&unknown.to_string()),
            "同步服务上没有登记名为 ready 的机器；已登记的有：hard, 小机"
        );
        let offline = Refusal::MachineOffline {
            keys: vec![key()],
            machine: "ready".to_string(),
            lasted: SignedDuration::from_mins(2),
        };
        assert_eq!(
            shown_here(&offline.to_string()),
            "S-2 不能在 ready 上启动：这台机器已离线 2分钟"
        );
        let away = Refusal::MachineAway {
            machine: "done".to_string(),
            lasted: SignedDuration::from_hours(3),
        };
        assert_eq!(
            shown_here(&away.to_string()),
            "done 已离开 3小时，不会得到新的工作项"
        );
        let too_hard = Refusal::TooHard {
            item: key(),
            difficulty: Some(Difficulty::Hard),
            machine: "hard".to_string(),
            limit: Difficulty::Hard,
        };
        assert_eq!(
            shown_here(&too_hard.to_string()),
            "S-2 的难度是困难，超过了 hard 的难度上限（困难）：配置里写了 \
             `[machines.hard] max_difficulty = \"hard\"`；可以改工作项的难度或这项设置，也可以换一台机器"
        );
        let warning = too_hard_by_now("S-2", Some(Difficulty::Hard), "hard", Difficulty::Easy);
        assert_eq!(
            shown_here(&warning.to_string()),
            "S-2 的难度现在是困难，超过了 hard 的难度上限（简单）：配置里写了 \
             `[machines.hard] max_difficulty = \"easy\"`；它不能在那里启动，除非改它的难度或\
             这项设置，或者换一台机器"
        );
        let wip =
            crate::service::warnings::wip_limit(Status::InProgress, Some("review"), 2, 1, false);
        assert_eq!(
            shown_here(&wip.to_string()),
            "“进行中”有 2 个工作项在 review 上；那里的 WIP 上限是 1"
        );
        let blocked = crate::service::warnings::handed_back_blocked("S-2", Some("hard"));
        assert_eq!(
            shown_here(&blocked.to_string()),
            "S-2 已阻塞：它在 hard 上的 Agent 正在等待你确认"
        );
        let main = Refusal::OnMainMachine {
            board: "demo".to_string(),
            machine: "ready".to_string(),
        };
        assert_eq!(
            shown_here(&main.to_string()),
            "看板 demo 只能在它的主机 ready 上修改"
        );
        let waiting = StoreError::WaitsToBeStarted {
            key: key(),
            standing: Message::new("waits until {} is online", ["ready".to_string()]),
        };
        assert_eq!(
            shown_here(&waiting.to_string()),
            "S-2 已经在启动队列里（等 ready 上线）"
        );
        let outside = Refusal::StartOutsideReady {
            key: key(),
            status: Status::InProgress,
        };
        assert_eq!(
            shown_here(&outside.to_string()),
            "S-2 处于“进行中”状态；请先把它移到“就绪”，再启动"
        );
        let excluded = Refusal::MachineExcluded {
            machine: "ready".to_string(),
        };
        assert_eq!(
            shown_here(&excluded.to_string()),
            "不给 ready 分配新的工作项：配置里写了 `[machines.ready] assign = false`"
        );

        // Its alias shows in every place where its name is a Machine, and not in a setting.
        let alias = |name: &str| (name == "hard").then(|| "书房".to_string());
        let shown = in_chinese(|| translate_written(&too_hard.to_string(), &alias));
        assert!(shown.contains("超过了 书房 的难度上限"), "{shown}");
        assert!(
            shown.contains("`[machines.hard] max_difficulty = \"hard\"`"),
            "{shown}"
        );
        let unknown = StoreError::MachineNotRegistered {
            name: "ready".to_string(),
            registered: vec!["hard".to_string(), "mini".to_string()],
        };
        let shown = in_chinese(|| translate_written(&unknown.to_string(), &alias));
        assert!(shown.contains("已登记的有：书房, mini"), "{shown}");
        let alias_known = |name: &str| match name {
            "hard" => Some("书房".to_string()),
            "mini" => Some("小机".to_string()),
            _ => None,
        };
        let shown = in_chinese(|| translate_written(&unknown.to_string(), &alias_known));
        assert!(shown.contains("已登记的有：书房, 小机"), "{shown}");
    }

    /// What Automatic Review says to the other Machine is said in Chinese as well.
    #[test]
    fn a_notice_from_another_machine_is_said_in_chinese() {
        let notice = crate::service::auto_review::Notice::Dispatched {
            key: key(),
            machine: "ready".to_string(),
        };
        assert_eq!(
            shown_here(&notice.to_string()),
            "S-2：轮到启动；已派发给 ready"
        );
        let notice = crate::service::auto_review::Notice::Checking {
            key: key(),
            tab: "w1:t2".to_string(),
        };
        assert_eq!(
            shown_here(&notice.to_string()),
            "S-2：正在标签页 w1:t2 中运行完成定义校验"
        );
        let notice = crate::service::auto_review::Notice::Waiting {
            key: key(),
            what: "starts it",
            reason: "its agent runs in another Herdr session".to_string(),
        };
        assert_eq!(
            shown_here(&notice.to_string()),
            "S-2：下次同步时会启动它（它的 Agent 在另一个 Herdr 会话里运行）"
        );
    }

    /// A duration that herdr-scrum wrote in the words of the CLI.
    #[test]
    fn a_duration_is_said_in_the_units_of_the_board() {
        for (english, chinese) in [
            ("0s", "0秒"),
            ("0m", "0秒"),
            ("12s", "12秒"),
            ("21m", "21分钟"),
            ("4h", "4小时"),
            ("4h 30m", "4小时"),
            ("2d", "2天"),
            ("2d 3h", "2天"),
            // What is not such a duration stays as it is.
            ("3", "3"),
            ("1h 0m", "1h 0m"),
            ("mini", "mini"),
        ] {
            assert_eq!(shown_here(english), chinese, "{english}");
        }
    }

    /// Under a minute, a refusal keeps the actual seconds on both boards; a minute and more is
    /// said as before.
    #[test]
    fn a_refusal_counts_seconds_in_its_first_minute() {
        for (seconds, english, chinese) in [
            (0, "0s", "0秒"),
            (20, "20s", "20秒"),
            (59, "59s", "59秒"),
            (60, "1m", "1分钟"),
            (90, "1m", "1分钟"),
            (3 * 60 * 60, "3h", "3小时"),
        ] {
            let refusal = Refusal::StartAway {
                key: key(),
                machine: "mini".to_string(),
                lasted: SignedDuration::from_secs(seconds),
            };
            let sent = refusal.to_string();
            let expected =
                format!("S-2 cannot be started on mini, which has been away for {english}");
            assert_eq!(sent, expected);
            assert_eq!(
                shown_here(&sent),
                format!("S-2 不能在 小机 上启动：这台机器已离开 {chinese}")
            );
        }
    }

    /// An older Main Machine writes `0m` for less than a minute. The board still shows it, not an
    /// error and not nothing.
    #[test]
    fn a_refusal_with_0m_from_an_older_machine_is_still_shown() {
        for (sent, chinese) in [
            (
                "S-2 cannot be started on mini, which has been away for 0m",
                "S-2 不能在 小机 上启动：这台机器已离开 0秒",
            ),
            (
                "mini has been away for 0m and gets no new items",
                "小机 已离开 0秒，不会得到新的工作项",
            ),
            (
                "S-2 cannot be started on mini, which has been offline for 0m",
                "S-2 不能在 小机 上启动：这台机器已离线 0秒",
            ),
        ] {
            assert_eq!(shown_here(sent), chinese, "{sent}");
        }
    }

    #[test]
    fn a_text_gives_back_the_values_that_it_was_made_with() {
        let values = |text, template| values_in(text, template);
        assert_eq!(
            values("S-1 is in m3", "{} is in {}"),
            Some(vec!["S-1", "m3"])
        );
        assert_eq!(values("a is b is c", "{} is {}"), Some(vec!["a", "b is c"]));
        assert_eq!(values("all of it", "all of it"), Some(vec![]));
        assert_eq!(values("一 is 二!", "{} is {}!"), Some(vec!["一", "二"]));
        for (text, template) in [
            (" is in m3", "{} is in {}"),
            ("S-1 is in ", "{} is in {}"),
            ("all of it!", "all of it"),
            ("S-1 is out of m3", "{} is in {}"),
        ] {
            assert_eq!(values(text, template), None, "{text}");
        }
    }
}
