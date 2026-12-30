//! Warnings that the board shows after a move, a Rework or an acceptance, in
//! English and in Chinese.

use std::path::Path;

use super::i18n::{in_chinese, is_translated};
use super::translate;
use crate::domain::{Difficulty, DodCheckResult, Message, Status};
use crate::service::warnings::{
    TEMPLATES, auto_review_did_not_start, auto_review_failed, auto_review_step_failed,
    dod_bypassed, dod_check_failure, dod_no_worktree, dod_not_met, dod_skipped_no_checkout,
    hand_back_unknown, handed_back_blocked, handed_back_exited, merge_queue_failed, not_ready,
    not_ready_bypassed, notification_failed, notifications_failed, reviewer_failure,
    rework_offline, start_queue_failed, too_hard_by_now, uncommitted_review, wip_limit,
};

/// The English to display and the Chinese on the board.
#[track_caller]
fn both(message: Message, english: &str, chinese: &str) {
    assert_eq!(message.to_string(), english);
    assert_eq!(translate(&message), english);
    assert_eq!(in_chinese(|| translate(&message)), chinese);
}

#[test]
fn every_warning_template_has_its_chinese() {
    for template in TEMPLATES {
        assert!(
            is_translated(template),
            "add the Chinese for this warning to src/tui/ui/i18n.rs: {template}"
        );
    }
}

#[test]
fn work_left_uncommitted() {
    both(
        uncommitted_review("S-1", Path::new("/demo/wt")),
        "S-1 worktree has uncommitted changes (/demo/wt); commit them before Review so the \
         reviewer diff and finalize merge include them",
        "S-1 的 worktree 里有未提交的改动（/demo/wt）；请在移到“评审”前提交，这样审核者的改动和\
         收尾合并才会包含它们",
    );
}

#[test]
fn an_item_that_has_become_too_hard_for_its_machine() {
    both(
        too_hard_by_now("S-1", Some(Difficulty::Hard), "mini", Difficulty::Medium),
        "S-1 is hard now, and mini only takes items up to medium: `[machines.mini] max_difficulty = \
         \"medium\"` in config.toml; it cannot be started there unless you change its difficulty or \
         this setting, or assign it to another machine",
        "S-1 的难度现在是困难，超过了 mini 的难度上限（中等）：配置里写了 `[machines.mini] \
         max_difficulty = \"medium\"`；它不能在那里启动，除非改它的难度或这项设置，或者换一台机器",
    );
}

#[test]
fn the_definition_of_ready_reminds_of_what_is_missing() {
    let problems = [
        Message::new("no acceptance criteria", []),
        Message::new("not estimated", []),
    ];
    both(
        not_ready("S-1", &problems),
        "S-1 is not ready: no acceptance criteria, not estimated",
        "S-1 未就绪：没有验收标准, 没有估点",
    );
    both(
        not_ready_bypassed("S-1", &problems),
        "S-1 is not ready: no acceptance criteria, not estimated \
         (Definition of Ready bypassed with --force)",
        "S-1 未就绪：没有验收标准, 没有估点（已用 --force 跳过就绪定义）",
    );
}

#[test]
fn the_definition_of_done_is_skipped_or_bypassed() {
    both(
        dod_bypassed("S-1"),
        "S-1: Definition of Done gate bypassed with --force (recorded)",
        "S-1：已用 --force 跳过完成定义校验（已记录）",
    );
    both(
        dod_skipped_no_checkout("S-1"),
        "S-1: Definition of Done checks skipped; the board has no repository checkout",
        "S-1：已跳过完成定义校验；看板没有仓库检出目录",
    );
    both(
        dod_no_worktree("S-1"),
        "S-1 has no worktree on this machine, so there is nothing to check or to report here",
        "S-1 在这台机器上没有 worktree，这里没有可以校验或报告的内容",
    );
}

#[test]
fn a_failed_definition_of_done_warns_with_its_output_unchanged() {
    let reviewer = reviewer_failure("tests pass", Some("flaky on CI"));
    both(
        reviewer.clone(),
        "tests pass (reviewer: flaky on CI)",
        "tests pass（审核者：flaky on CI）",
    );
    both(
        reviewer_failure("changelog", None),
        "changelog (reviewer marked it unmet)",
        "changelog（审核者认为未满足）",
    );
    let check = DodCheckResult {
        text: "tests pass".to_string(),
        command: "cargo test".to_string(),
        passed: false,
        exit_code: Some(101),
        output: "boom\n".to_string(),
        commit: None,
        machine: None,
    };
    let failed = dod_check_failure(&check);
    both(
        failed.clone(),
        "tests pass (`cargo test` exit 101): boom",
        "tests pass（`cargo test` 退出码 101）: boom",
    );
    both(
        dod_not_met("S-1", &[reviewer, failed]),
        "S-1 does not meet the Definition of Done:\n  - tests pass (reviewer: flaky on CI)\n  \
         - tests pass (`cargo test` exit 101): boom",
        "S-1 不满足完成定义：\n  - tests pass（审核者：flaky on CI）\n  \
         - tests pass（`cargo test` 退出码 101）: boom",
    );
}

#[test]
fn automatic_review_did_not_start() {
    both(
        auto_review_did_not_start("S-1", "disk full"),
        "S-1: Automatic Review did not start: disk full",
        "S-1：自动审核没有启动：disk full",
    );
    both(
        auto_review_failed("disk full"),
        "Automatic Review: disk full",
        "自动审核：disk full",
    );
    both(
        auto_review_step_failed("S-1", "disk full"),
        "S-1: Automatic Review: disk full",
        "S-1：自动审核：disk full",
    );
}

#[test]
fn a_notification_that_was_not_sent() {
    both(
        notifications_failed("disk full"),
        "notifications: disk full",
        "通知：disk full",
    );
    both(
        notification_failed("osascript exited with 1: boom"),
        "notification: osascript exited with 1: boom",
        "通知失败：osascript exited with 1: boom",
    );
}

#[test]
fn the_queues_could_not_go_on() {
    both(
        merge_queue_failed("disk full"),
        "Merge Queue: disk full",
        "合并队列：disk full",
    );
    both(
        start_queue_failed("disk full"),
        "Start Queue: disk full",
        "启动队列：disk full",
    );
}

#[test]
fn an_item_given_back_to_its_agent() {
    both(
        handed_back_blocked("S-1", None),
        "S-1 is Blocked: its agent is Waiting for Approval",
        "S-1 已阻塞：它的 Agent 正在等待你确认",
    );
    both(
        handed_back_blocked("S-1", Some("mini")),
        "S-1 is Blocked: its agent on mini is Waiting for Approval",
        "S-1 已阻塞：它在 mini 上的 Agent 正在等待你确认",
    );
    both(
        handed_back_exited("S-1", None),
        "S-1 is in Review again: its agent has exited",
        "S-1 又回到了“评审”：它的 Agent 已退出",
    );
    both(
        handed_back_exited("S-1", Some("mini")),
        "S-1 is in Review again: its agent on mini has exited",
        "S-1 又回到了“评审”：它在 mini 上的 Agent 已退出",
    );
    both(
        hand_back_unknown("S-1", "cannot read Herdr"),
        "cannot tell whether the agent of S-1 is working: cannot read Herdr; if it is, run \
         `sync` before it stops, or the board will miss that",
        "无法判断 S-1 的 Agent 是否正在工作：cannot read Herdr；如果它正在工作，请在它停下前\
         运行 `sync`，否则看板会错过",
    );
}

#[test]
fn the_wip_limit_reminds_in_chinese() {
    both(
        wip_limit(Status::InProgress, None, 2, 1, false),
        "In Progress has 2 item(s); the WIP limit is 1",
        "“进行中”有 2 个工作项；WIP 上限是 1",
    );
    both(
        wip_limit(Status::InProgress, Some("air"), 3, 2, false),
        "In Progress has 3 item(s) on air; the WIP limit there is 2",
        "“进行中”有 3 个工作项在 air 上；那里的 WIP 上限是 2",
    );
    both(
        wip_limit(Status::InProgress, Some("air"), 3, 2, true),
        "air has 3 item(s) In Progress or on their way; the WIP limit there is 2",
        "air 上有 3 个工作项在进行中或已派出；那里的 WIP 上限是 2",
    );
    both(
        wip_limit(Status::Review, None, 3, 0, false),
        "Review has 3 item(s); the WIP limit is 0",
        "“评审”有 3 个工作项；WIP 上限是 0",
    );
}

#[test]
fn a_rework_at_an_offline_machine() {
    both(
        rework_offline("mini"),
        "mini is offline; it gets the reason once it is back",
        "mini 离线；恢复连接后会收到原因",
    );
}
