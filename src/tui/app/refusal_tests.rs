//! What the board says when a guard that it shares with the CLI refuses something.
//! `tests/integration/refusals.rs` has the same cases for the CLI.

use std::process::Command;

use crossterm::event::{KeyCode, KeyModifiers};

use super::agents::accepted;
use super::test_support::*;
use super::{App, Keymap};
use crate::config::Config;
use crate::domain::{EntryVerdict, ReviewVerdict, Status};
use crate::process;
use crate::service::{MoveOptions, move_one};
use crate::store::{EntryVerdicts, NewQueuedStart, NewReview};
use crate::tui::ui;

/// A board whose items S-1, S-2 and so on have these statuses.
fn board(config: &str, statuses: &[Status]) -> App {
    let mut app = test_app();
    app.config = toml::from_str::<Config>(config).expect("config");
    let on_the_way = [Status::Ready, Status::InProgress, Status::Review];
    for status in statuses {
        let item = app
            .store
            .create_item(app.board.id, &sample_new_item("work"), None)
            .expect("item");
        let steps = on_the_way.iter().position(|step| step == status);
        for step in &on_the_way[..steps.map_or(0, |at| at + 1)] {
            app.store
                .move_item(app.board.id, &item.key, *step)
                .expect("move");
        }
    }
    load_all_items(&mut app);
    app
}

fn press(app: &mut App, code: KeyCode) {
    app.handle_key(code, KeyModifiers::NONE);
}

/// What the status line says after `act`, in English and in Chinese.
fn refused(app: &mut App, act: impl Fn(&mut App)) -> [String; 2] {
    let show = |app: &mut App| {
        app.view.clear_status();
        act(app);
        let status = app.view.status.to_string();
        assert!(app.view.status_is_error, "{status}");
        assert!(!status.contains("--force"), "{status}");
        status
    };
    let english = show(app);
    [english, ui::in_chinese(|| show(app))]
}

/// Choose `target` in the picker, for the marked items or else for S-1.
fn move_to(target: Status) -> impl Fn(&mut App) {
    move |app| {
        app.select_item("S-1");
        press(app, KeyCode::Char('m'));
        let view = &mut app.view;
        let (options, selected) = match (&mut view.batch_move, &mut view.move_picker) {
            (Some(picker), _) => (&picker.options, &mut picker.selected),
            (None, Some(picker)) => (&picker.options, &mut picker.selected),
            (None, None) => panic!("no picker: {}", view.status),
        };
        *selected = options
            .iter()
            .position(|status| *status == target)
            .expect("a legal move");
        press(app, KeyCode::Enter);
    }
}

fn mark(app: &mut App, keys: &[&str]) {
    app.view.marked = keys.iter().map(|key| key.to_string()).collect();
}

/// Accept S-1 as the worker behind `d` does, which opens a database of its own.
fn accept(app: &mut App) {
    let (board, config) = (app.board.clone(), app.config.clone());
    let options = MoveOptions {
        skip_herdr: true,
        ..MoveOptions::default()
    };
    let moved = move_one(
        &mut app.store,
        &board,
        &config,
        "S-1",
        Status::Done,
        options,
    );
    let update = accepted(
        "S-1".to_string(),
        moved,
        &app.view.machine_aliases,
        &app.view.keymap,
    );
    app.start_tx.send(update).expect("send");
    app.poll_start_results();
}

#[test]
fn an_acceptance_warning_is_in_chinese() {
    let dod = "[dod]\nenforce = \"warn\"\nitems = [{ text = \"tests pass\", check = \"true\" }]\n";
    let run = || {
        let mut app = board(dod, &[Status::Review]);
        accept(&mut app);
        app.view.status.to_string()
    };
    assert_eq!(
        run(),
        "S-1 accepted as Done · S-1: Definition of Done checks skipped; the board has no \
         repository checkout"
    );
    assert_eq!(
        ui::in_chinese(run),
        "已接受 S-1，并移到“完成” · S-1：已跳过完成定义校验；看板没有仓库检出目录"
    );
}

#[test]
fn open_dependencies() {
    let mut app = board("", &[Status::Ready, Status::Ready]);
    app.store
        .add_dependency(app.board.id, "S-1", "S-2")
        .expect("dependency");
    let [en, zh] = [
        "S-1 is blocked by S-2; finish or cancel those first",
        "S-1 依赖的 S-2 还没有完成；请先完成或取消它们",
    ];

    let single = refused(&mut app, move_to(Status::InProgress));
    assert_eq!(single, [format!("move: {en}"), format!("移动：{zh}")]);

    mark(&mut app, &["S-1", "S-2"]);
    let batch = refused(&mut app, move_to(Status::InProgress));
    let prefixed = [format!("batch move: {en}"), format!("批量移动：{zh}")];
    assert_eq!(batch, prefixed);
}

/// They were queued, by this board or by another process.
#[test]
fn an_item_in_the_start_queue() {
    let mut app = board("", &[Status::Ready, Status::Ready]);
    app.store
        .add_dependency(app.board.id, "S-1", "S-2")
        .expect("dependency");
    let request = NewQueuedStart {
        agent: "claude",
        agent_args: None,
        limit: None,
    };
    let keys = ["S-1".to_string()];
    app.store
        .queue_starts(app.board.id, &keys, request)
        .expect("queue");
    mark(&mut app, &["S-1"]);

    assert_eq!(
        refused(&mut app, |app| press(app, KeyCode::Char('s'))),
        [
            "all marked items are queued already; press Esc to clear the marks, \
             then s on an item to take it out",
            "标记的工作项都已经在启动队列里；先按 Esc 清除标记，再在工作项上按 s 取消排队",
        ]
    );
    // Only another item that cannot be started stands in the way.
    app.store
        .move_item(app.board.id, "S-2", Status::Backlog)
        .expect("move");
    mark(&mut app, &["S-1", "S-2"]);
    assert_eq!(
        refused(&mut app, |app| press(app, KeyCode::Char('s'))),
        [
            "S-2 is Backlog; move it to Ready before starting",
            "S-2 处于“待办”状态；请先把它移到“就绪”，再启动",
        ]
    );
}

#[test]
fn open_dependencies_of_an_item_to_return() {
    let mut app = board("", &[Status::Review, Status::Ready]);
    app.store
        .add_dependency(app.board.id, "S-1", "S-2")
        .expect("dependency");
    app.select_item("S-1");

    let rework = refused(&mut app, |app| press(app, KeyCode::Char('w')));

    assert_eq!(
        rework,
        [
            "S-1 is blocked by S-2; finish or cancel those first",
            "S-1 依赖的 S-2 还没有完成；请先完成或取消它们",
        ]
    );
}

#[test]
fn the_definition_of_ready() {
    let rules = "[dor]\nenforce = \"block\"\nrequire_acceptance = true\nmax_points = 2\n";
    let mut app = board(rules, &[Status::Backlog, Status::Backlog]);
    let [en, zh] = [
        "S-1 is not ready: no acceptance criteria, 3 points is above 2; split it; \
         fix that first (e edits the item)",
        "S-1 未就绪：没有验收标准, 3 点超过上限 2，请拆分；请先解决这些问题（按 e 编辑工作项）",
    ];

    let single = refused(&mut app, move_to(Status::Ready));
    assert_eq!(single, [format!("move: {en}"), format!("移动：{zh}")]);

    mark(&mut app, &["S-1", "S-2"]);
    let batch = refused(&mut app, move_to(Status::Ready));
    let prefixed = [format!("batch move: {en}"), format!("批量移动：{zh}")];
    assert_eq!(batch, prefixed);

    app.view.keymap = Keymap::from_config(&[("edit".into(), "x".into())].into());
    let [rebound, _] = refused(&mut app, move_to(Status::Ready));
    assert!(rebound.contains("(x edits the item)"), "{rebound}");
}

#[test]
fn the_order_of_done() {
    let mut app = board("", &[Status::Review]);
    app.store
        .move_item(app.board.id, "S-1", Status::Done)
        .expect("move");
    load_all_items(&mut app);
    app.select_item("S-1");
    assert_eq!(
        refused(&mut app, |app| press(app, KeyCode::Char('['))),
        [
            "Done is sorted by completion time; its items cannot be reordered",
            "“完成”列按完成时间排序，不能调整其中工作项的顺序",
        ]
    );
}

#[test]
fn the_order_of_review() {
    let mut app = board("", &[Status::Review, Status::Review]);
    app.select_item("S-1");
    assert_eq!(
        refused(&mut app, |app| press(app, KeyCode::Char(']'))),
        [
            "Review is sorted by what is dealt with first; its items cannot be reordered",
            "“评审”列按处理的先后排序，不能调整其中工作项的顺序",
        ]
    );
}

#[test]
fn the_order_of_what_goes_on() {
    let mut app = board("", &[Status::InProgress, Status::InProgress]);
    app.store
        .move_item(app.board.id, "S-2", Status::Blocked)
        .expect("block");
    load_all_items(&mut app);
    for (key, english, chinese) in [("S-1", "In Progress", "进行中"), ("S-2", "Blocked", "阻塞")]
    {
        app.select_item(key);
        for bracket in ['[', ']'] {
            assert_eq!(
                refused(&mut app, |app| press(app, KeyCode::Char(bracket))),
                [
                    format!(
                        "{english} is sorted by how long its items have been there; \
                         they cannot be reordered"
                    ),
                    format!("“{chinese}”列按进入这一列的时间排序，不能调整其中工作项的顺序"),
                ]
            );
        }
    }
}

#[test]
fn the_order_of_the_start_queue() {
    let mut app = board("", &[Status::Ready, Status::Ready, Status::Ready]);
    // S-1 starts at once, and S-2 waits for its place.
    for key in ["S-1", "S-2"] {
        let request = NewQueuedStart {
            agent: "claude",
            agent_args: None,
            limit: Some(1),
        };
        app.store
            .queue_starts(app.board.id, &[key.to_string()], request)
            .expect("queue");
    }
    app.reload();
    for (key, expected) in [
        (
            "S-1",
            [
                "S-1 is being started; it cannot be reordered",
                "S-1 正在启动，不能调整它的顺序",
            ],
        ),
        (
            "S-2",
            [
                "S-2 is sorted by its place in the start queue; it cannot be reordered",
                "S-2 按启动队列的先后排序，不能调整它的顺序",
            ],
        ),
    ] {
        app.select_item(key);
        for bracket in ['[', ']'] {
            let said = refused(&mut app, |app| press(app, KeyCode::Char(bracket)));
            assert_eq!(said, expected);
        }
    }
}

#[test]
fn a_failed_check_of_the_definition_of_done() {
    let checks = r#"
        [dod]
        enforce = "block"
        items = [{ text = "no leftovers", check = "find . -name '{}'; echo nope; exit 1" }]
    "#;
    let mut app = board(checks, &[Status::Review]);
    let repo = tempfile::tempdir().expect("tempdir");
    app.board.repo_root = Some(repo.path().display().to_string());

    assert_eq!(
        refused(&mut app, accept),
        [
            "finalize: S-1 does not meet the Definition of Done (w returns it for Rework): \
             no leftovers (`find . -name '{}'; echo nope; exit 1` exit 1): nope",
            "收尾：S-1 不满足完成定义（按 w 退回返工）：\
             no leftovers（`find . -name '{}'; echo nope; exit 1` 退出码 1）: nope",
        ]
    );
}

/// Without a check in it, the Definition of Done does not rule a batch out.
#[test]
fn an_entry_of_the_definition_of_done_that_the_reviewer_found_unmet() {
    let entries = "[dod]\nenforce = \"block\"\nitems = [{ text = \"docs updated\" }]\n";
    let mut app = board(entries, &[Status::Review, Status::Review]);
    let board = app.board.id;
    app.store
        .start_review(NewReview {
            auto_review: None,
            board_id: board,
            key: "S-1",
            reviewer_agent: "review-demo-s-1",
            agent_kind: "claude",
            instead_of: None,
            reviewer_pane: None,
            reviewer_workspace: None,
            reviewer_tab: None,
            token: "t",
            base_ref: None,
            head_ref: None,
            commit: None,
            settled: &[],
        })
        .expect("start review");
    let unmet = [EntryVerdict {
        text: "docs updated".to_string(),
        met: false,
        note: None,
        checked_commit: None,
    }];
    let verdicts = EntryVerdicts {
        dod: &unmet,
        ..EntryVerdicts::default()
    };
    app.store
        .finish_review(
            board,
            "S-1",
            ReviewVerdict::Rejected,
            None,
            "t",
            false,
            verdicts,
        )
        .expect("reject");
    mark(&mut app, &["S-1", "S-2"]);

    assert_eq!(
        refused(&mut app, move_to(Status::Done)),
        [
            "batch move: S-1 does not meet the Definition of Done (w returns it for Rework): \
             docs updated (reviewer marked it unmet)",
            "批量移动：S-1 不满足完成定义（按 w 退回返工）：docs updated（审核者认为未满足）",
        ]
    );
}

#[test]
fn checks_that_are_running() {
    let checks = "[dod]\nitems = [{ text = \"tests pass\", check = \"true\" }]\n";
    let mut app = board(checks, &[Status::Review]);
    let round = app
        .store
        .request_check(app.board.id, "S-1", None)
        .expect("request");
    assert!(app.store.begin_check(round.id).expect("begin"));

    assert_eq!(
        refused(&mut app, accept),
        [
            "finalize: the DoD checks of S-1 are running; accept it once they are done",
            "收尾：S-1 的完成定义校验正在运行；请等它们结束后再接受",
        ]
    );

    app.store
        .set_check_tab(round.id, "w1", Some("w1:t2"))
        .expect("tab");
    assert_eq!(
        refused(&mut app, accept),
        [
            "finalize: the DoD checks of S-1 are running in tab w1:t2; \
             wait for them or stop them there, then accept it again",
            "收尾：S-1 的完成定义校验正在标签页 w1:t2 中运行；\
             请等它们结束，或到那里停止它们，再重新接受",
        ]
    );
}

#[test]
fn a_batch_to_done_with_a_finalizer_or_with_checks() {
    let review = [Status::Review, Status::Review];
    let mut app = board("[finalize]\nagent = \"codex\"\n", &review);
    mark(&mut app, &["S-1", "S-2"]);
    assert_eq!(
        refused(&mut app, move_to(Status::Done)),
        [
            "batch move: bulk Done is disabled while [finalize] is enabled; \
             accept the items one at a time (d)",
            "批量移动：启用 [finalize] 时不能批量移到完成；请逐个接受（按 d）",
        ]
    );

    let checks = "[dod]\nitems = [{ text = \"tests pass\", check = \"true\" }]\n";
    let mut app = board(checks, &review);
    mark(&mut app, &["S-1", "S-2"]);
    let [_, zh] = refused(&mut app, move_to(Status::Done));
    assert!(zh.contains("请逐个接受"), "{zh}");
}

/// Every key that starts, reviews, returns or accepts an item in the wrong status.
#[test]
fn a_status_that_does_not_allow_it() {
    let mut app = board("", &[Status::Backlog]);
    app.select_item("S-1");
    for (key, en, zh) in [
        (
            's',
            "S-1 is Backlog; move it to Ready before starting",
            "S-1 处于“待办”状态；请先把它移到“就绪”，再启动",
        ),
        (
            'v',
            "S-1 is Backlog; only Review items can be reviewed",
            "S-1 处于“待办”状态；只有“评审”状态的工作项可以审核",
        ),
        (
            'w',
            "S-1 is Backlog; only an item in Review can be returned for Rework",
            "S-1 处于“待办”状态；只有“评审”状态的工作项可以退回返工",
        ),
        (
            'd',
            "S-1 is Backlog; Done can only be accepted from Review",
            "S-1 处于“待办”状态；只有“评审”状态的工作项可以接受为“完成”",
        ),
    ] {
        let said = refused(&mut app, |app| press(app, KeyCode::Char(key)));
        assert_eq!(said, [en, zh]);
    }
}

#[test]
fn a_batch_to_start_names_every_item_that_may_not() {
    let mut app = board("", &[Status::Ready, Status::Backlog, Status::Ready]);
    app.store
        .archive_item(app.board.id, "S-1")
        .expect("archive");
    mark(&mut app, &["S-1", "S-2", "S-3"]);

    assert_eq!(
        refused(&mut app, |app| press(app, KeyCode::Char('s'))),
        [
            "S-1 is archived; restore it first (Space · A) · \
             S-2 is Backlog; move it to Ready before starting",
            "S-1 已归档；请先恢复它（Space · A） · \
             S-2 处于“待办”状态；请先把它移到“就绪”，再启动",
        ]
    );
}

/// Somebody else has moved the item in the meantime.
#[test]
fn an_item_that_changed_while_the_form_was_open() {
    let mut app = board("", &[Status::Ready]);
    app.select_item("S-1");
    press(&mut app, KeyCode::Char('s'));
    let form = app.view.start_form.clone().expect("form");
    app.store
        .move_item(app.board.id, "S-1", Status::Backlog)
        .expect("move");
    assert_eq!(
        refused(&mut app, |app| {
            app.view.start_form = Some(form.clone());
            app.run_start();
        }),
        [
            "start: S-1 is Backlog; move it to Ready before starting",
            "启动：S-1 处于“待办”状态；请先把它移到“就绪”，再启动",
        ]
    );

    // What a worker reports waits for the form to close.
    app.view.start_form = None;
    assert_eq!(
        refused(&mut app, accept),
        [
            "finalize: the item is Backlog now and cannot go to Done",
            "收尾：工作项现在处于“待办”状态，不能移到“完成”",
        ]
    );
}

#[test]
fn a_rework_whose_agent_cannot_take_the_reason() {
    let mut app = board("", &[Status::Review]);
    app.store
        .link_item(app.board.id, "S-1", None, Some("w1:p1"), None, Some("dev"))
        .expect("link");
    load_all_items(&mut app);
    app.select_item("S-1");
    let dir = tempfile::tempdir().expect("tempdir");
    let rework = |app: &mut App| press(app, KeyCode::Char('w'));

    herdr_listing(dir.path(), "w1:p1", "blocked");
    assert_eq!(
        refused(&mut app, rework),
        [
            "S-1 stays in Review: dev is Waiting for Approval; \
             answer it first (f), then return the item again",
            "S-1 留在“评审”：dev 正在等待你确认；请先回答它（按 f），再重新退回工作项",
        ]
    );

    herdr_running(dir.path(), "echo '{}'");
    assert_eq!(
        refused(&mut app, rework),
        [
            "S-1 stays in Review: cannot tell whether its agent is still running: \
             herdr response is missing `result`",
            "S-1 留在“评审”：无法判断它的 Agent 是否还在运行：\
             herdr response is missing `result`",
        ]
    );
}

/// The dry run finds out what a real start or review would, without a worker.
#[test]
fn a_repository_that_nothing_can_start_from() {
    let dry_run = |key: char| {
        move |app: &mut App| {
            app.select_item("S-1");
            press(app, KeyCode::Char(key));
            app.view.start_form.as_mut().expect("form").dry_run = true;
            app.run_start();
        }
    };
    let no_repository = [
        "board demo has no repo_root; open it from a repository",
        "看板 demo 没有仓库根目录（repo_root）；请在仓库里打开它",
    ];
    for (status, key, en, zh) in [
        (Status::Ready, 's', "start", "启动"),
        (Status::Review, 'v', "review", "审核"),
    ] {
        let mut app = board("", &[status]);
        let [said_en, said_zh] = no_repository;
        let said = [format!("{en}: {said_en}"), format!("{zh}：{said_zh}")];
        assert_eq!(refused(&mut app, dry_run(key)), said);
    }

    let worktrees = "workspace_mode = \"worktree\"\n[worktree]\nbase_branch = \"develop\"\n";
    let mut app = board(worktrees, &[Status::Ready]);
    let repo = tempfile::tempdir().expect("tempdir");
    let init = process::status(
        Command::new("git")
            .args(["init", "--quiet"])
            .arg(repo.path()),
    );
    assert!(init.expect("git").success());
    app.board.repo_root = Some(repo.path().display().to_string());
    let path = repo.path().display();
    assert_eq!(
        refused(&mut app, dry_run('s')),
        [
            format!(
                "start: base branch develop does not exist or has no commit yet; create it, \
                 or set [worktree] base_branch to another local branch: {path}"
            ),
            format!(
                "启动：基础分支 develop 不存在或还没有提交；请创建它，\
                 或把 [worktree] base_branch 设为另一个本地分支：{path}"
            ),
        ]
    );
}

#[test]
fn an_item_that_is_assigned_to_a_machine() {
    let mut app = board("", &[Status::Ready, Status::Ready, Status::InProgress]);
    let assign = |app: &mut App, key: &str| {
        let keys = [key.to_string()];
        app.store.assign_items(app.board.id, &keys, Some("mini"))
    };
    assign(&mut app, "S-1").expect("assign");
    app.reload();
    let [en, zh] = [
        "S-1 is assigned to the machine mini, so it cannot be started here; \
         press M to cancel the assignment",
        "S-1 已分配给机器 mini，不能在这里启动；按 M 可以取消分配",
    ];

    // Alone, and as one of several.
    for marked in [&[][..], &["S-1", "S-2"]] {
        mark(&mut app, marked);
        app.select_item("S-1");
        let texts = refused(&mut app, |app| press(app, KeyCode::Char('s')));
        assert!(texts[0].ends_with(en), "{}", texts[0]);
        assert!(texts[1].ends_with(zh), "{}", texts[1]);
        assert!(app.view.start_form.is_none());
    }
    mark(&mut app, &[]);

    // The other way round, while an agent works on an item here.
    app.store
        .link_item(app.board.id, "S-3", None, Some("w1:p1"), None, Some("dev"))
        .expect("link");
    app.reload();
    let texts = refused(&mut app, |app| {
        app.select_item("S-3");
        app.handle_key(KeyCode::Char('M'), KeyModifiers::SHIFT);
        press(app, KeyCode::Enter);
    });
    assert_eq!(
        texts,
        [
            "assign: S-3 is linked to dev on this computer; unlink it first (U)",
            "分配：S-3 在这台电脑上关联了 dev；请先解除关联（按 U）",
        ]
    );
}
