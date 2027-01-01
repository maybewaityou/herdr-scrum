//! Warnings that the board shows after a move, a Rework or an acceptance, in
//! English and in Chinese.

use std::path::Path;

use super::i18n::{in_chinese, is_translated};
use super::translate;
use crate::domain::{Difficulty, DodCheckResult, Message, Status};
use crate::service::warnings::{
    TEMPLATES, auto_review_did_not_start, auto_review_failed, auto_review_step_failed, combine,
    criteria_json_ignored, dod_bypassed, dod_check_failure, dod_coverage_missing,
    dod_coverage_unmet, dod_json_ignored, dod_no_worktree, dod_not_met, dod_skipped_merged,
    dod_skipped_no_checkout, hand_back_unknown, handed_back_blocked, handed_back_exited,
    hub_not_have_dispatch, incoming_branch_left_behind, incoming_worktree_replaced,
    linked_agent_replaced, merge_queue_failed, no_listener_for_answer, no_listener_to_hub,
    not_copied, not_ready, not_ready_bypassed, notification_failed, notifications_failed,
    other_work_not_begun, other_work_stays_here, plan_points_ignored, reviewer_failure,
    rework_offline, round_cleanup_failed, start_queue_failed, timebox_failed, too_hard_by_now,
    uncommitted_review, wip_limit, with_key, worktree_mode_fallback,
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
fn a_rework_does_not_go_to_another_agent_of_the_same_name() {
    both(
        linked_agent_replaced("S-1", "claude"),
        "the linked agent of S-1 is gone; claude is another agent, so a new one gets the reason",
        "S-1 关联的 Agent 已经不在；claude 是另一个 Agent，所以改由新启动的 Agent 接收退回原因",
    );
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
fn reused_items_keep_the_points_they_have_on_the_board() {
    both(
        plan_points_ignored("S-1", Some(5), 2),
        "S-1 already has 5 points on the board; the 2 points in the plan do not take effect",
        "S-1 在看板上已有 5 点；计划里的 2 点不会生效",
    );
    both(
        plan_points_ignored("S-1", None, 2),
        "S-1 has no points on the board; the 2 points in the plan do not take effect",
        "S-1 在看板上没有点数；计划里的 2 点不会生效",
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
        dod_skipped_merged("S-1", "main"),
        "S-1: Definition of Done checks skipped; all commits of its branch are in main already",
        "S-1：已跳过完成定义校验；它的分支的提交都已经在 main 里",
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
        wip_limit(Status::InProgress, None, 2, 1, true),
        "In Progress has 2 item(s), including those still starting; the WIP limit is 1",
        "“进行中”有 2 个工作项，其中有的还在启动；WIP 上限是 1",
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

#[test]
fn a_start_warns_in_chinese() {
    both(
        worktree_mode_fallback("/demo", "shared"),
        "worktree mode needs a Git repository; /demo is not one, so shared mode is used",
        "worktree 模式需要 Git 仓库；/demo 不是 Git 仓库，所以改用 `shared` 模式",
    );
    both(
        other_work_not_begun("S-1", "refs/scrum/other/S-1"),
        "there is other work on S-1, which its agent does not begin with; it is kept at \
         refs/scrum/other/S-1",
        "S-1 上还有别的工作，它的 Agent 不会带着这些工作开始；这些工作保存在 refs/scrum/other/S-1",
    );
    both(
        not_copied("/demo/wt", "local/a, local/b"),
        "not copied, because Git does not ignore them in /demo/wt: local/a, local/b",
        "没有复制，因为 Git 在 /demo/wt 里不忽略它们：local/a, local/b",
    );
}

#[test]
fn a_dispatch_warns_in_chinese() {
    both(
        other_work_stays_here("S-1", "refs/scrum/other/S-1"),
        "there is other work on S-1, which stays on this computer; it is kept at \
         refs/scrum/other/S-1",
        "S-1 上还有别的工作，它留在这台电脑上；保存在 refs/scrum/other/S-1",
    );
    both(
        hub_not_have_dispatch("network down"),
        "the hub does not have it yet: network down; the background timer tries again every minute",
        "同步服务还没有收到它：network down；后台定时器每分钟会再试一次",
    );
    both(
        no_listener_for_answer(),
        "nothing on this computer listens for the answer, so the item stays Ready until \
         `herdr-scrum watch install` has set that up",
        "这台电脑上没有监听回答的进程，所以工作项会停在“就绪”，直到用 \
         `herdr-scrum watch install` 设置好",
    );
    both(
        no_listener_to_hub(),
        "nothing on this computer listens to the hub, so what waits for another machine is not \
         started until `herdr-scrum watch install` has set that up",
        "这台电脑上没有监听同步服务的进程，所以等待其它机器的工作项不会启动，直到用 \
         `herdr-scrum watch install` 设置好",
    );
    both(
        with_key("S-1", hub_not_have_dispatch("network down")),
        "S-1: the hub does not have it yet: network down; the background timer tries again every \
         minute",
        "S-1：同步服务还没有收到它：network down；后台定时器每分钟会再试一次",
    );
    both(
        combine(vec![no_listener_for_answer(), no_listener_to_hub()]).expect("two warnings"),
        "nothing on this computer listens for the answer, so the item stays Ready until \
         `herdr-scrum watch install` has set that up; nothing on this computer listens to the \
         hub, so what waits for another machine is not started until `herdr-scrum watch \
         install` has set that up",
        "这台电脑上没有监听回答的进程，所以工作项会停在“就绪”，直到用 \
         `herdr-scrum watch install` 设置好；这台电脑上没有监听同步服务的进程，所以等待其它机器的\
         工作项不会启动，直到用 `herdr-scrum watch install` 设置好",
    );
}

#[test]
fn taking_in_work_warns_in_chinese() {
    both(
        incoming_worktree_replaced("/demo/wt", "refs/scrum/other/S-1"),
        "the uncommitted changes in /demo/wt had gone to the other machine, so what has come \
         back takes their place; they are kept at refs/scrum/other/S-1",
        "/demo/wt 里未提交的改动已经去了另一台机器，所以回来的工作取代了它们；那些改动保存在 \
         refs/scrum/other/S-1",
    );
    both(
        incoming_branch_left_behind("scrum/demo/s-1", "abc1234"),
        "scrum/demo/s-1 was at abc1234, which is not part of the work that has arrived",
        "scrum/demo/s-1 原来在 abc1234，那个提交不属于已经到达的工作",
    );
}

#[test]
fn sync_and_review_warn_in_chinese() {
    both(
        round_cleanup_failed("disk full"),
        "round cleanup: disk full",
        "清理已结束的审核、收尾和校验：disk full",
    );
    both(
        timebox_failed("disk full"),
        "timebox: disk full",
        "时间盒：disk full",
    );
    both(
        criteria_json_ignored("S-1"),
        "--criteria-json ignored: S-1 has no acceptance criteria",
        "--criteria-json 已忽略：S-1 没有验收标准",
    );
    both(
        dod_json_ignored(12),
        "--dod-json ignored: no Definition of Done is configured (12 bytes)",
        "--dod-json 已忽略：没有配置完成定义（12 字节）",
    );
    both(
        dod_coverage_missing("Tests pass, Docs"),
        "an approval must report every Definition of Done entry with --dod-json; missing: \
         Tests pass, Docs",
        "通过审核时必须用 --dod-json 报告每一项完成定义；缺少：Tests pass, Docs",
    );
    both(
        dod_coverage_unmet("Tests pass"),
        "the review approves an item whose Definition of Done is unmet: Tests pass",
        "这次审核通过的工作项有未满足的完成定义：Tests pass",
    );
}
