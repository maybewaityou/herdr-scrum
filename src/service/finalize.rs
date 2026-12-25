use std::path::{Path, PathBuf};
use std::process::Command;

use anyhow::{Context, anyhow};
use serde::Serialize;

use crate::config::{AgentLanguage, FinalizeConfig};
use crate::domain::{Board, Item, ItemFinalize, Status};
use crate::herdr::{Herdr, WorktreeEntry};
use crate::service::start::{
    StartOutcome, agent_token, close_start_target, create_finalize_tab, unique_agent_name,
    worktree_branch,
};
use crate::store::{NewFinalize, Store};

/// Options for starting a finalizer agent.
#[derive(Debug, Clone)]
pub struct FinalizeOptions {
    pub agent_kind: String,
    pub agent_args: Vec<String>,
    pub dry_run: bool,
    /// Language for the brief and the finalizer's replies.
    pub language: AgentLanguage,
}

/// The worktree/source information collected before starting a finalizer.
#[derive(Debug, Clone)]
pub struct FinalizeTarget {
    /// Git repository used for worktree listing and removal.
    pub repo: PathBuf,
    /// Checkout where the merge runs (the source checkout, not the worktree).
    pub source: PathBuf,
    pub worktree: Option<WorktreeEntry>,
    /// Branch to merge, when a linked worktree exists.
    pub branch: Option<String>,
    /// Ref to merge into, when a merge is needed.
    pub base_ref: Option<String>,
}

impl FinalizeTarget {
    pub fn worktree_path(&self) -> Option<String> {
        self.worktree.as_ref().map(|worktree| worktree.path.clone())
    }
}

#[derive(Debug, Clone, Serialize)]
pub struct FinalizeFinish {
    pub finalize: ItemFinalize,
    pub item: Item,
    /// Non-fatal cleanup problems, for example closing an already-gone tab.
    pub warnings: Vec<String>,
    /// Workspace of the removed worktree, still open. The finalizer usually runs
    /// in it and dies with it, so the caller closes it as its very last step.
    #[serde(skip)]
    pub worktree_workspace: Option<String>,
}

/// Resolve the merge/cleanup target for an item.
///
/// `None` means there is nothing for a finalizer to do: no worktree branch and
/// no Herdr surfaces. Boards without a repository also resolve to `None`.
pub fn finalize_target(
    herdr: &Herdr,
    board: &Board,
    item: &Item,
    config: &FinalizeConfig,
) -> anyhow::Result<Option<FinalizeTarget>> {
    let has_link = item.workspace_id.is_some()
        || item.pane_id.is_some()
        || item.tab_id.is_some()
        || item.agent_name.is_some();

    let Some(repo_root) = board.repo_root.as_deref().map(PathBuf::from) else {
        return Ok(None);
    };
    if !repo_root.is_dir() {
        return Ok(None);
    }

    let branch = worktree_branch(board, item);
    let listed = herdr.worktree_list(&repo_root).ok();
    let worktree = listed.as_ref().and_then(|listed| {
        listed
            .worktrees
            .iter()
            .find(|entry| entry.branch.as_deref() == Some(branch.as_str()))
            .cloned()
    });
    if worktree.is_none() && !has_link {
        return Ok(None);
    }

    let source = listed
        .as_ref()
        .and_then(|listed| listed.source.as_ref())
        .and_then(|source| source.source_checkout_path.clone())
        .map(PathBuf::from)
        .unwrap_or_else(|| repo_root.clone());

    let base_ref = match &worktree {
        Some(_) => match config.base_branch() {
            Some(base) => Some(base.to_string()),
            None => Some(git_current_branch(&source).with_context(|| {
                "resolve the merge base; set [finalize] base_branch if the source checkout is detached"
            })?),
        },
        None => config.base_branch().map(str::to_string),
    };

    Ok(Some(FinalizeTarget {
        repo: repo_root,
        source,
        branch: worktree.as_ref().map(|_| branch.clone()),
        worktree,
        base_ref,
    }))
}

/// Start a finalizer agent for a Review item.
///
/// Returns `Ok(None)` when there is nothing to finalize; the caller should
/// perform the ordinary Review -> Done move in that case. The item stays in
/// Review until the finalizer calls `item finalize finish`.
pub fn request_finalize(
    store: &mut Store,
    board: &Board,
    item: &Item,
    config: &FinalizeConfig,
    options: &FinalizeOptions,
) -> anyhow::Result<Option<StartOutcome>> {
    if item.status != Status::Review {
        return Err(anyhow!(
            "{} is {}; only Review items can be finalized",
            item.key,
            item.status.label()
        ));
    }
    let herdr = Herdr::new();
    let Some(target) = finalize_target(&herdr, board, item, config)? else {
        return Ok(None);
    };

    if let Some(review) = store.current_review(item.id)?
        && review.is_pending()
    {
        return Err(anyhow!(
            "{} has a pending agent review by {}; finish or cancel it before finalizing",
            item.key,
            review.reviewer_agent
        ));
    }
    if let Some(finalize) = store.current_finalize(item.id)?
        && finalize.is_pending()
    {
        return Err(anyhow!(
            "{} already has a pending finalize by {}; run `herdr-scrum item finalize show {}`",
            item.key,
            finalize.agent,
            item.key
        ));
    }

    let label = format!("{} · finalize", item_label(item));
    let token = agent_token();
    let agent = unique_agent_name(
        &format!("finalize-{}", item.key.to_ascii_lowercase()),
        &herdr,
    )?;
    let prompt = build_finalize_prompt(board, item, &target, config, &token, &options.language);

    if options.dry_run {
        return Ok(Some(StartOutcome {
            key: item.key.clone(),
            workspace_id: None,
            tab_id: None,
            pane_id: None,
            agent_name: agent,
            workspace_label: format!("{} · scrum", board.name),
            tab_label: label,
            workspace_mode: "shared".to_string(),
            branch: target.branch.clone(),
            worktree_path: target.worktree_path(),
            prompt,
            agent_args: options.agent_args.clone(),
            dry_run: true,
            prompt_error: None,
            warning: None,
        }));
    }

    let spawn = create_finalize_tab(store, &herdr, board, item, &target.source, &label)?;

    // Write the pending row before booting the agent: the TUI can then show
    // "finalizing…" as soon as the tab exists, instead of waiting for herdr to
    // start the agent. Roll the row back if the agent cannot be started.
    let worktree_path = target.worktree_path();
    let source = target.source.to_string_lossy().to_string();
    if let Err(error) = store.start_finalize(NewFinalize {
        board_id: board.id,
        key: &item.key,
        agent: &agent,
        pane_id: Some(&spawn.pane_id),
        workspace_id: Some(&spawn.workspace_id),
        tab_id: spawn.tab_id.as_deref(),
        token: &token,
        base_ref: target.base_ref.as_deref(),
        head_ref: target.branch.as_deref(),
        worktree_path: worktree_path.as_deref(),
        source_checkout: Some(source.as_str()),
    }) {
        close_start_target(&herdr, &spawn);
        return Err(error.into());
    }

    if let Err(error) = herdr.agent_start(
        &agent,
        &options.agent_kind,
        &spawn.pane_id,
        &options.agent_args,
    ) {
        let _ = store.cancel_finalize(board.id, &item.key, Some("finalizer agent failed to start"));
        close_start_target(&herdr, &spawn);
        return Err(error).with_context(|| format!("start finalizer agent {agent}"));
    }

    if let Err(error) = herdr.agent_prompt(&agent, &prompt) {
        let _ = store.cancel_finalize(
            board.id,
            &item.key,
            Some("finalizer prompt delivery failed"),
        );
        close_start_target(&herdr, &spawn);
        return Err(error).with_context(|| format!("send the finalize brief to agent {agent}"));
    }

    let worktree_path = target.worktree_path();
    Ok(Some(StartOutcome {
        key: item.key.clone(),
        workspace_id: Some(spawn.workspace_id),
        tab_id: spawn.tab_id,
        pane_id: Some(spawn.pane_id),
        agent_name: agent,
        workspace_label: format!("{} · scrum", board.name),
        tab_label: label,
        workspace_mode: "shared".to_string(),
        branch: target.branch,
        worktree_path,
        prompt,
        agent_args: options.agent_args.clone(),
        dry_run: false,
        prompt_error: None,
        warning: None,
    }))
}

/// Verify the merge, remove the worktree, move the item to Done, then close the
/// implementation surfaces.
///
/// Done cannot be taken back, so whatever can still fail comes before it: Git
/// refuses to remove a worktree with uncommitted work, and the item then stays
/// in Review with nothing closed.
pub fn finish_finalize(
    store: &mut Store,
    board: &Board,
    item: &Item,
    token: &str,
    note: Option<&str>,
) -> anyhow::Result<FinalizeFinish> {
    let finalize = store
        .current_finalize(item.id)?
        .filter(ItemFinalize::is_pending)
        .ok_or_else(|| anyhow!("{} has no pending finalize", item.key))?;
    if finalize.token != token {
        return Err(anyhow!(
            "finalize token for {} does not match the finalizer's token",
            item.key
        ));
    }
    if item.status != Status::Review {
        return Err(anyhow!(
            "{} is {}; only Review items can be finalized",
            item.key,
            item.status.label()
        ));
    }

    let mut merge_commit = None;
    if let (Some(head), Some(base)) = (finalize.head_ref.as_deref(), finalize.base_ref.as_deref()) {
        let source = finalize
            .source_checkout
            .as_deref()
            .map(PathBuf::from)
            .or_else(|| board.repo_root.as_deref().map(PathBuf::from))
            .ok_or_else(|| anyhow!("no source checkout recorded for this finalize"))?;
        if !branch_is_merged(&source, head, base)? {
            return Err(anyhow!(
                "branch {head} is not merged into {base}; merge it first, then retry finalize"
            ));
        }
        // The base tip right after the verified merge anchors the Increment
        // in the Sprint Review. Best effort: a missing commit is not fatal.
        merge_commit = rev_parse(&source, base);
    }

    let herdr = Herdr::new();
    let mut warnings = Vec::new();
    let worktree_workspace = match remove_worktree(&herdr, board, &finalize, &mut warnings) {
        Ok(workspace) => workspace,
        Err(error) => {
            let _ = store.fail_finalize(board.id, &item.key, token, Some(&error.to_string()));
            return Err(error);
        }
    };

    let outcome = store
        .finish_finalize(board.id, &item.key, token, note, merge_commit.as_deref())
        .context("complete finalize")?;
    close_implementation_surfaces(
        &herdr,
        board,
        item,
        &finalize,
        worktree_workspace.as_deref(),
        &mut warnings,
    );
    Ok(FinalizeFinish {
        finalize: outcome.finalize,
        item: outcome.item,
        warnings,
        worktree_workspace,
    })
}

fn rev_parse(repo: &std::path::Path, reference: &str) -> Option<String> {
    let output = std::process::Command::new("git")
        .arg("-C")
        .arg(repo)
        .args(["rev-parse", "--verify", "--quiet"])
        .arg(format!("{reference}^{{commit}}"))
        .output()
        .ok()?;
    if !output.status.success() {
        return None;
    }
    let commit = String::from_utf8_lossy(&output.stdout).trim().to_string();
    (!commit.is_empty()).then_some(commit)
}

/// Remove the item's checkout and return the workspace Herdr has open for it.
///
/// This is only the first half of `herdr worktree remove`, which also closes the
/// workspace and so would kill a finalizer in there before Done is recorded.
fn remove_worktree(
    herdr: &Herdr,
    board: &Board,
    finalize: &ItemFinalize,
    warnings: &mut Vec<String>,
) -> anyhow::Result<Option<String>> {
    let Some(repo) = board.repo_root.as_deref().map(PathBuf::from) else {
        return Ok(None);
    };
    let listed = match herdr.worktree_list(&repo) {
        Ok(listed) => Some(listed),
        Err(error) => {
            warnings.push(format!("herdr worktree list failed: {error}"));
            None
        }
    };
    let entry = listed.as_ref().and_then(|listed| {
        listed.worktrees.iter().find(|entry| {
            (finalize.head_ref.is_some() && entry.branch.as_deref() == finalize.head_ref.as_deref())
                || (finalize.worktree_path.is_some()
                    && Some(entry.path.as_str()) == finalize.worktree_path.as_deref())
        })
    });
    let Some(entry) = entry else {
        // Herdr no longer knows the worktree; make sure Git does not either.
        if let Some(path) = finalize.worktree_path.as_deref()
            && worktree_registered(&repo, path)?
        {
            git_worktree_remove(&repo, path)?;
        }
        return Ok(None);
    };
    if !entry.is_linked_worktree {
        // Never remove the source checkout.
        return Ok(None);
    }

    if worktree_registered(&repo, &entry.path)? {
        git_worktree_remove(&repo, &entry.path)?;
    } else {
        warnings.push(format!("worktree {} was already gone", entry.path));
    }
    Ok(entry
        .open_workspace_id
        .clone()
        .filter(|workspace| !workspace.is_empty()))
}

fn close_implementation_surfaces(
    herdr: &Herdr,
    board: &Board,
    item: &Item,
    finalize: &ItemFinalize,
    worktree_workspace: Option<&str>,
    warnings: &mut Vec<String>,
) {
    let item_workspace = item.workspace_id.as_deref();
    if item_workspace.is_some() && item_workspace == worktree_workspace {
        // The caller closes it, with every tab in it.
        return;
    }
    let finalizer_workspace = finalize.workspace_id.as_deref();
    let board_workspace = board.workspace_id.as_deref();

    // A shared-mode item is one tab in the board workspace. A dedicated item
    // workspace is closed as a whole, unless it is the finalizer's own.
    if let Some(workspace) = item_workspace
        && Some(workspace) != board_workspace
        && Some(workspace) != finalizer_workspace
        && let Err(error) = herdr.workspace_close(workspace)
    {
        warnings.push(format!("close workspace {workspace}: {error}"));
    }

    if let Some(tab) = item.tab_id.as_deref()
        && Some(tab) != finalize.tab_id.as_deref()
        && (item_workspace == board_workspace
            || item_workspace.is_none()
            || item_workspace == finalizer_workspace)
        && let Err(error) = herdr.tab_close(tab)
    {
        warnings.push(format!("close tab {tab}: {error}"));
    }
}

/// How a finalizer should call this very build: by name when a shell would find
/// it under that name, by its quoted path otherwise.
///
/// Herdr does not put plugins on PATH, and older builds stay on disk after an
/// update. A finalizer that had to look for the CLI could pick one of those,
/// and would then finish the way that version did.
fn own_command() -> String {
    let name = "herdr-scrum";
    let Ok(exe) = std::env::current_exe().and_then(|exe| exe.canonicalize()) else {
        return name.to_string();
    };
    // The board often runs with the Herdr server's bare PATH. An agent's shell
    // reads the user's startup files and usually has ~/.local/bin on top.
    let path = std::env::var_os("PATH").unwrap_or_default();
    let local = std::env::var_os("HOME").map(|home| Path::new(&home).join(".local/bin"));
    let found = std::env::split_paths(&path)
        .chain(local)
        .map(|dir| dir.join(name))
        .find(|file| file.is_file());
    if found.and_then(|file| file.canonicalize().ok()).as_ref() == Some(&exe) {
        return name.to_string();
    }
    format!("'{}'", exe.to_string_lossy().replace('\'', r"'\''"))
}

fn build_finalize_prompt(
    board: &Board,
    item: &Item,
    target: &FinalizeTarget,
    config: &FinalizeConfig,
    token: &str,
    language: &AgentLanguage,
) -> String {
    let none = if language.is_chinese() {
        "（无）"
    } else {
        "(none)"
    };
    let acceptance = item.acceptance.as_deref().unwrap_or(none);
    let description = item.description.as_deref().unwrap_or(none);
    let scrum = own_command();
    let merge = match (
        target.branch.as_deref(),
        target.base_ref.as_deref(),
        target.worktree_path().as_deref(),
    ) {
        (Some(branch), Some(base), worktree) => {
            let args = config.merge_args().join(" ");
            let worktree = worktree.unwrap_or(if language.is_chinese() {
                "（未报告）"
            } else {
                "(not reported)"
            });
            if language.is_chinese() {
                format!(
                    "该工作项的检出目录是 {worktree}，位于分支 `{branch}` 上。\n\
在 {source} 中把它合并到 `{base}`。先检出基础分支：\n\
  git -C {source} checkout {base}\n\
  git -C {source} merge {args} {branch}\n\
finish 命令会校验 `{branch}` 是 `{base}` 的祖先，因此请使用合并（而不是 squash 或 cherry-pick）。不要推送，也不要使用 `--force`。",
                    source = target.source.display(),
                    args = args,
                    branch = branch,
                    base = base,
                )
            } else {
                format!(
                    "The item's checkout is {worktree} on branch `{branch}`.\n\
Merge it into `{base}` in {source}. Start by checking out the base branch:\n\
  git -C {source} checkout {base}\n\
  git -C {source} merge {args} {branch}\n\
The finish command verifies that `{branch}` is an ancestor of `{base}`, so use a merge \
(not a squash or cherry-pick). Do not push and do not use `--force`.",
                    source = target.source.display(),
                    args = args,
                    branch = branch,
                    base = base,
                )
            }
        }
        _ if language.is_chinese() => "没有可合并的关联 worktree 分支。请验证结果后继续；\
finish 命令只会关闭实现工作区/标签页/Agent。"
            .to_string(),
        _ => "There is no linked worktree branch to merge. Verify the result and continue; \
the finish command only closes the implementation workspace/tab/agent."
            .to_string(),
    };

    let mut prompt = if language.is_chinese() {
        format!(
            "完成 Scrum 工作项 {key}：{title}\n\n\
源检出：{source}\n\
仓库：{repo}\n\
看板：{board}\n\
类型：{kind}\n\
优先级：P{priority}\n\n\
描述：\n{description}\n\n\
验收标准：\n{acceptance}\n\n\
你是完成者（finalizer）。人工已从 Review 接受了该工作项，因此只有你的合并与清理成功，它才能进入 Done。\n\n\
{merge}\n\n\
规则：\n\
- 只在本地合并。不要推送、不要改写历史、不要强制合并。\n\
- 如果合并冲突，只在解决方式显然时解决，否则停止并记录失败。\n\
- 合并后运行相关测试或构建命令。\n\
- 绝不要打印或分享 token；只在下面的命令中使用它。\n\n\
成功时，照抄以下命令记录完成：\n\
  {scrum} --board {board} item finalize finish {key} --note \"...\" --token {token}\n\n\
如果合并或测试失败，让工作项留在 Review 并记录原因：\n\
  {scrum} --board {board} item finalize fail {key} --note \"...\" --token {token}\n\n\
finish 命令会校验合并、移除 Git worktree、把工作项移到 Done，最后关闭实现工作区/标签页/Agent。\
如果你就运行在那个工作区里，你会随它一起结束：把 finish 作为最后一步，要交代的都写进 --note。",
            key = item.key,
            title = item.title,
            kind = item.kind,
            priority = item.priority,
            description = description,
            acceptance = acceptance,
            source = target.source.display(),
            repo = target.repo.display(),
            board = board.slug,
            merge = merge,
            token = token,
        )
    } else {
        format!(
            "Finalize Scrum item {key}: {title}\n\n\
Source checkout: {source}\n\
Repository: {repo}\n\
Board: {board}\n\
Type: {kind}\n\
Priority: P{priority}\n\n\
Description:\n{description}\n\n\
Acceptance criteria:\n{acceptance}\n\n\
You are the finalizer. A human accepted this item from Review, so it must not move to Done \
until your merge and cleanup succeed.\n\n\
{merge}\n\n\
Rules:\n\
- Merge locally only. Do not push, do not rewrite history, and do not force a merge.\n\
- If the merge conflicts, resolve it only when the resolution is obvious. Otherwise stop \
and record the failure.\n\
- Run the relevant tests or build commands after merging.\n\
- Never print or share the token; use it only in the commands below.\n\n\
On success, record completion with this exact command:\n\
  {scrum} --board {board} item finalize finish {key} --note \"...\" --token {token}\n\n\
If the merge or tests fail, leave the item in Review and record why:\n\
  {scrum} --board {board} item finalize fail {key} --note \"...\" --token {token}\n\n\
The finish command verifies the merge, removes the Git worktree, moves the item to Done, and \
closes the implementation workspace/tab/agent last. If you run in that workspace, you are closed \
with it: make finish your last step and put everything worth keeping in `--note`.",
            key = item.key,
            title = item.title,
            kind = item.kind,
            priority = item.priority,
            description = description,
            acceptance = acceptance,
            source = target.source.display(),
            repo = target.repo.display(),
            board = board.slug,
            merge = merge,
            token = token,
        )
    };

    if let Some(directive) = language.reply_directive() {
        prompt.push_str("\n\n");
        prompt.push_str(&directive);
    }
    prompt
}

fn item_label(item: &Item) -> String {
    let mut label = format!("[{}] {}", item.key, item.title);
    if label.chars().count() > 80 {
        label = label.chars().take(77).collect::<String>() + "...";
    }
    label
}

fn git_current_branch(repo: &Path) -> anyhow::Result<String> {
    let output = git(repo, &["rev-parse", "--abbrev-ref", "HEAD"])?;
    let branch = String::from_utf8_lossy(&output).trim().to_string();
    if branch.is_empty() || branch == "HEAD" {
        return Err(anyhow!(
            "the source checkout {} is detached; set [finalize] base_branch",
            repo.display()
        ));
    }
    Ok(branch)
}

pub fn branch_is_merged(repo: &Path, head: &str, base: &str) -> anyhow::Result<bool> {
    let output = Command::new("git")
        .arg("-C")
        .arg(repo)
        .args(["merge-base", "--is-ancestor", head, base])
        .output()
        .with_context(|| format!("run git merge-base in {}", repo.display()))?;
    if output.status.success() {
        return Ok(true);
    }
    if output.status.code() == Some(1) {
        return Ok(false);
    }
    Err(anyhow!(
        "git merge-base --is-ancestor {head} {base} failed in {}: {}",
        repo.display(),
        String::from_utf8_lossy(&output.stderr).trim()
    ))
}

fn worktree_registered(repo: &Path, path: &str) -> anyhow::Result<bool> {
    let target = Path::new(path);
    Ok(git_worktree_paths(repo)?
        .iter()
        .any(|entry| same_path(entry, target)))
}

/// Git canonicalises worktree paths (`/var/...` may be reported as
/// `/private/var/...` on macOS), so compare resolved paths when possible.
fn same_path(left: &Path, right: &Path) -> bool {
    if left == right {
        return true;
    }
    match (std::fs::canonicalize(left), std::fs::canonicalize(right)) {
        (Ok(left), Ok(right)) => left == right,
        _ => false,
    }
}

fn git_worktree_paths(repo: &Path) -> anyhow::Result<Vec<PathBuf>> {
    let output = git(repo, &["worktree", "list", "--porcelain"])?;
    let mut paths = Vec::new();
    for line in String::from_utf8_lossy(&output).lines() {
        if let Some(path) = line.strip_prefix("worktree ") {
            paths.push(PathBuf::from(path.trim()));
        }
    }
    Ok(paths)
}

fn git_worktree_remove(repo: &Path, path: &str) -> anyhow::Result<()> {
    let output = Command::new("git")
        .arg("-C")
        .arg(repo)
        .args(["worktree", "remove", path])
        .output()
        .with_context(|| format!("run git worktree remove in {}", repo.display()))?;
    if output.status.success() {
        return Ok(());
    }
    Err(anyhow!(
        "git worktree remove {path} failed in {}: {}",
        repo.display(),
        String::from_utf8_lossy(&output.stderr).trim()
    ))
}

fn git(repo: &Path, args: &[&str]) -> anyhow::Result<Vec<u8>> {
    let output = Command::new("git")
        .arg("-C")
        .arg(repo)
        .args(args)
        .output()
        .with_context(|| format!("run git {} in {}", args.join(" "), repo.display()))?;
    if !output.status.success() {
        return Err(anyhow!(
            "git {} failed in {}: {}",
            args.join(" "),
            repo.display(),
            String::from_utf8_lossy(&output.stderr).trim()
        ));
    }
    Ok(output.stdout)
}
