//! 项目目录的 git 查询与受限推送：
//! 状态/分支/提交/行级 diff 全部在进程内完成（`gix` + `similar`，不启动子进程）；
//! 唯一的写操作是 `push_current`——走 git CLI 推送当前分支，且只推到已设置的上游。
//!
//! 路径一律按项目目录解析，拒绝 `..` 和绝对路径。

use anyhow::{Context, Result, anyhow, bail};
use gix::bstr::{BString, ByteSlice};
use serde::Serialize;
use similar::{ChangeTag, TextDiff};
use std::collections::BTreeMap;
use std::path::{Path, PathBuf};
use std::time::Duration;

/// 单个改动文件。
#[derive(Debug, Clone, Serialize)]
pub struct GitChange {
    /// 相对项目目录的路径（正斜杠）。
    pub path: String,
    /// 状态码：`M` / `A` / `D` / `??`。
    pub status: String,
    /// 中文标签：新增 / 修改 / 删除。
    pub label: String,
    /// 未跟踪的新文件：没有历史版本，直接展示全文。
    pub untracked: bool,
}

/// diff 的一行。
#[derive(Debug, Clone, Serialize)]
pub struct DiffLine {
    /// `add` / `del` / `ctx`。
    pub op: &'static str,
    pub text: String,
}

/// 项目目录所在的 git 仓库。
struct Repo {
    repo: gix::Repository,
    /// 项目目录相对仓库根的路径前缀（正斜杠；空串表示项目目录就是仓库根）。
    prefix: String,
}

impl Repo {
    fn open(dir: &Path) -> Option<Self> {
        let repo = gix::discover(dir).ok()?;
        repo.workdir()?;
        let workdir = repo.workdir()?.to_path_buf();
        let prefix = relative_prefix(&workdir, dir);
        Some(Self { repo, prefix })
    }

    /// 仓库内路径 → 项目目录内的相对路径；不在项目目录下时返回 None。
    fn local_path(&self, repo_path: &str) -> Option<String> {
        if self.prefix.is_empty() {
            return Some(repo_path.to_string());
        }
        repo_path
            .strip_prefix(&format!("{}/", self.prefix))
            .map(str::to_string)
    }

    /// 项目目录内的相对路径 → 仓库内路径。
    fn repo_path(&self, relative: &str) -> String {
        if self.prefix.is_empty() {
            relative.to_string()
        } else {
            format!("{}/{}", self.prefix, relative)
        }
    }

    fn workdir(&self) -> PathBuf {
        self.repo
            .workdir()
            .map(Path::to_path_buf)
            .unwrap_or_default()
    }
}

/// 项目目录是不是在 git 仓库里。
pub fn is_repo(dir: &Path) -> bool {
    Repo::open(dir).is_some()
}

/// 所属仓库根目录（展示用）；不在仓库里返回 None。
pub fn repo_root(dir: &Path) -> Option<PathBuf> {
    Repo::open(dir).map(|repo| repo.workdir())
}

/// 一条提交的摘要信息（给「改动」页的分支卡用）。
#[derive(Debug, Clone, Serialize)]
pub struct GitCommitInfo {
    /// 短哈希，位数跟仓库的 `core.abbrev` 配置走。
    pub hash: String,
    /// 提交说明的第一行。
    pub subject: String,
    /// 提交时间（committer time，UNIX 秒）。
    pub time: i64,
    /// 作者名。
    pub author: String,
}

/// 一个分支的概要。
#[derive(Debug, Clone, Serialize)]
pub struct GitBranchInfo {
    /// 短名：本地分支 `main`，远程分支 `origin/main`。
    pub name: String,
    pub is_remote: bool,
    /// 是不是 HEAD 当前所在的分支（远程分支恒为 false）。
    pub is_current: bool,
    /// 分支尖端提交的短哈希。
    pub hash: String,
    /// 分支最新一条提交的说明。
    pub subject: String,
    /// 分支最新一条提交的时间（UNIX 秒）。
    pub time: i64,
}

/// 仓库分支总览。
#[derive(Debug, Serialize)]
pub struct GitBranches {
    /// HEAD 当前分支短名；HEAD 分离（不指向任何分支）时为 None。
    pub current: Option<String>,
    /// 当前分支的推送远程名，如 `origin`；没设置上游时为 None。
    pub push_remote: Option<String>,
    /// 当前分支在远程上的对应分支短名（不含远程名前缀），如 `main`。
    pub upstream_branch: Option<String>,
    /// 本地分支在前、远程分支在后，各按名字排序。
    pub branches: Vec<GitBranchInfo>,
}

/// 按分支查看的提交列表（纯预览，不动工作区）。
#[derive(Debug, Serialize)]
pub struct GitCommits {
    /// 查看的分支短名；空串表示 HEAD 当前位置（可能已分离）。
    pub branch: String,
    /// 查看的是不是 HEAD 当前所在的分支。
    pub is_current: bool,
    /// 当前分支有没有设置上游（推送目标）。
    pub has_upstream: bool,
    /// 看的分支相对参照多出的提交数：当前分支比上游多，其他分支比 HEAD 多。
    pub ahead: u64,
    /// 看的分支相对参照缺少的提交数。
    pub behind: u64,
    pub commits: Vec<GitCommitInfo>,
}

/// HEAD 当前所在的本地分支短名；HEAD 分离或仓库未提交任何东西时返回 None。
fn head_branch(repo: &gix::Repository) -> Option<String> {
    let name = repo.head_name().ok()??;
    let text = name.as_bstr().to_str_lossy().to_string();
    text.strip_prefix("refs/heads/").map(str::to_string)
}

/// 从提交 id 提取展示用的摘要信息；对象损坏时返回 None（跳过即可）。
fn commit_info(id: gix::Id<'_>) -> Option<GitCommitInfo> {
    let commit = id.object().ok()?.into_commit();
    let message = commit.message().ok()?;
    let time = commit.time().ok()?;
    let author = commit.author().ok();
    Some(GitCommitInfo {
        hash: id.shorten().ok()?.to_string(),
        subject: String::from_utf8_lossy(message.title).to_string(),
        time: time.seconds,
        author: author
            .map(|a| String::from_utf8_lossy(a.name).to_string())
            .unwrap_or_default(),
    })
}

/// 从 A 能走到、但从 B 走不到的提交数（等价 `git rev-list --count A ^B`）。
fn count_reachable(repo: &gix::Repository, from: gix::ObjectId, hidden: gix::ObjectId) -> u64 {
    let walk = repo.rev_walk([from]).with_hidden([hidden]).all();
    let Ok(walk) = walk else {
        return 0;
    };
    walk.count() as u64
}

/// 列出仓库所有本地/远程分支，附各自最新提交；HEAD 分离时 `current` 为 None。
pub fn branches(dir: &Path) -> Result<GitBranches> {
    let Some(wrapper) = Repo::open(dir) else {
        bail!("项目目录不是 git 仓库：{}", dir.display());
    };
    let repo = &wrapper.repo;
    let current = head_branch(repo);
    // 当前分支的推送目标：远程名 + 远程上的分支名（与跟踪分支对应）。
    let (push_remote, upstream_branch) = if let Some(short) = current.as_deref() {
        let full = gix::refs::FullName::try_from(format!("refs/heads/{short}").as_str()).ok();
        let tracking = full
            .as_ref()
            .and_then(|f| {
                repo.branch_remote_tracking_ref_name(f.as_ref(), gix::remote::Direction::Push)
            })
            .and_then(|r| r.ok())
            .map(|name| name.as_bstr().to_str_lossy().to_string());
        let remote = repo
            .branch_remote_name(short, gix::remote::Direction::Push)
            .map(|name| name.as_bstr().to_str_lossy().to_string());
        let branch = tracking
            .as_deref()
            .zip(remote.as_deref())
            .and_then(|(tracking, remote)| {
                tracking
                    .strip_prefix(&format!("refs/remotes/{remote}/"))
                    .map(str::to_string)
            });
        (remote, branch)
    } else {
        (None, None)
    };

    let mut locals = Vec::new();
    let mut remotes = Vec::new();
    for reference in repo.references()?.all()? {
        let Ok(mut reference) = reference else {
            continue;
        };
        let full = reference.name().as_bstr().to_str_lossy().to_string();
        let (is_remote, short) = if let Some(rest) = full.strip_prefix("refs/heads/") {
            (false, rest.to_string())
        } else if let Some(rest) = full.strip_prefix("refs/remotes/") {
            (true, rest.to_string())
        } else {
            continue;
        };
        // origin/HEAD 这类符号链接别名不算分支。
        if is_remote && short.ends_with("/HEAD") {
            continue;
        }
        let Ok(id) = reference.peel_to_id() else {
            continue;
        };
        let Some(info) = commit_info(id) else {
            continue;
        };
        let branch = GitBranchInfo {
            is_current: !is_remote && current.as_deref() == Some(short.as_str()),
            name: short.clone(),
            is_remote,
            hash: info.hash,
            subject: info.subject,
            time: info.time,
        };
        if is_remote {
            remotes.push(branch);
        } else {
            locals.push(branch);
        }
    }
    locals.sort_by(|a, b| a.name.cmp(&b.name));
    remotes.sort_by(|a, b| a.name.cmp(&b.name));
    locals.extend(remotes);
    Ok(GitBranches {
        current,
        push_remote,
        upstream_branch,
        branches: locals,
    })
}

/// 列出指定分支（或 HEAD）的提交；同时给出它相对参照的领先/落后数。
///
/// - 看当前分支：参照是它的上游跟踪分支；
/// - 看其他分支：参照是当前 HEAD（只读对比，不切换）。
/// - `branch` 传空串或 `HEAD` 表示 HEAD 当前位置；不认识的分支名返回错误。
pub fn branch_commits(dir: &Path, branch: &str, limit: usize) -> Result<GitCommits> {
    let Some(wrapper) = Repo::open(dir) else {
        bail!("项目目录不是 git 仓库：{}", dir.display());
    };
    let repo = &wrapper.repo;
    let current = head_branch(repo);
    let head_id = repo.head_id().ok().map(|id| id.detach());

    let requested = branch.trim();
    if requested.contains("..") || requested.starts_with('-') || requested.len() > 300 {
        bail!("非法的分支名：{branch}");
    }

    let (spec, is_current) = if requested.is_empty() || requested == "HEAD" {
        ("HEAD".to_string(), true)
    } else if current.as_deref() == Some(requested) {
        (format!("refs/heads/{requested}"), true)
    } else {
        (format!("refs/heads/{requested}"), false)
    };
    let Ok(tip) = repo.rev_parse_single(spec.as_str()) else {
        // 本地分支不存在时再试远程跟踪分支（如 origin/xxx）。
        let alt = format!("refs/remotes/{requested}");
        let Ok(tip) = repo.rev_parse_single(alt.as_str()) else {
            bail!("找不到分支：{branch}");
        };
        return Ok(commits_for(repo, requested, tip.detach(), head_id, limit));
    };
    let tip = tip.detach();

    if is_current {
        // 当前分支：参照上游；上游没设置就如实告诉前端。
        if let Some(short) = current.as_deref() {
            let full = gix::refs::FullName::try_from(format!("refs/heads/{short}").as_str()).ok();
            let tracking = full
                .as_ref()
                .and_then(|f| {
                    repo.branch_remote_tracking_ref_name(f.as_ref(), gix::remote::Direction::Push)
                })
                .and_then(|r| r.ok())
                .map(|name| name.as_bstr().to_str_lossy().to_string());
            if let Some(tracking) = tracking {
                if let Ok(upstream) = repo.rev_parse_single(tracking.as_str()) {
                    let ahead = count_reachable(repo, tip, upstream.detach());
                    let behind = count_reachable(repo, upstream.detach(), tip);
                    return Ok(GitCommits {
                        branch: short.to_string(),
                        is_current: true,
                        has_upstream: true,
                        ahead,
                        behind,
                        commits: list_commits(repo, tip, limit),
                    });
                }
            }
        }
        return Ok(GitCommits {
            branch: current.unwrap_or_else(|| requested.to_string()),
            is_current: true,
            has_upstream: false,
            ahead: 0,
            behind: 0,
            commits: list_commits(repo, tip, limit),
        });
    }
    Ok(commits_for(repo, requested, tip, head_id, limit))
}

/// 组装「看其他分支」的结果：领先/落后相对当前 HEAD。
fn commits_for(
    repo: &gix::Repository,
    branch: &str,
    tip: gix::ObjectId,
    head_id: Option<gix::ObjectId>,
    limit: usize,
) -> GitCommits {
    let Some(head) = head_id else {
        // 没有任何提交（空仓库），只列提交本身。
        return GitCommits {
            branch: branch.to_string(),
            is_current: false,
            has_upstream: false,
            ahead: 0,
            behind: 0,
            commits: list_commits(repo, tip, limit),
        };
    };
    let ahead = count_reachable(repo, tip, head);
    let behind = count_reachable(repo, head, tip);
    GitCommits {
        branch: branch.to_string(),
        is_current: false,
        has_upstream: false,
        ahead,
        behind,
        commits: list_commits(repo, tip, limit),
    }
}

/// 从 `tip` 往回取最多 `limit` 条提交（时间近似从新到旧）。
fn list_commits(repo: &gix::Repository, tip: gix::ObjectId, limit: usize) -> Vec<GitCommitInfo> {
    let Ok(walk) = repo.rev_walk([tip]).all() else {
        return Vec::new();
    };
    walk.filter_map(|info| info.ok())
        .filter_map(|info| commit_info(info.id()))
        .take(limit)
        .collect()
}

/// 一次成功推送的结果。
#[derive(Debug, Serialize)]
pub struct PushOutcome {
    /// 推送的本地分支。
    pub branch: String,
    /// 推到的远程名（如 `origin`）。
    pub remote: String,
    /// 远程上的目标分支。
    pub upstream_branch: String,
    /// 本次推上去的提交数。
    pub pushed: u64,
}

/// 把当前分支推送到它自己的上游（走 git CLI 子进程）。
///
/// 限制：
/// - 只推 HEAD 所在的分支，且只推到该分支已设置的上游，绝不另起目标；
/// - 不加 `--force`，拒绝时如实报错；
/// - 不修改任何 git 配置；
/// - `GIT_TERMINAL_PROMPT=0` 禁用交互式凭据提示，需要输密码的认证会直接失败而不是卡死。
pub async fn push_current(dir: &Path, timeout_secs: u64) -> Result<PushOutcome> {
    let current = branches(dir)?;
    let Some(branch) = current.current.clone() else {
        bail!("HEAD 处于分离状态（不在任何分支上），无法推送");
    };
    let (Some(remote), Some(upstream)) =
        (current.push_remote.clone(), current.upstream_branch.clone())
    else {
        bail!("分支 {branch} 没有设置推送目标，请先在终端里执行一次 git push -u");
    };
    let commits = branch_commits(dir, &branch, 1)?;
    let pushed = commits.ahead;
    if pushed == 0 {
        bail!("分支 {branch} 没有需要推送的提交");
    }

    let mut cmd = tokio::process::Command::new("git");
    cmd.arg("-C")
        .arg(dir)
        .args(["push", "--no-progress"])
        .arg(&remote)
        .arg(format!("refs/heads/{branch}:refs/heads/{upstream}"))
        .env("GIT_TERMINAL_PROMPT", "0")
        .env("GIT_OPTIONAL_LOCKS", "0");
    #[cfg(windows)]
    {
        const CREATE_NO_WINDOW: u32 = 0x0800_0000;
        cmd.creation_flags(CREATE_NO_WINDOW);
    }

    let output = tokio::time::timeout(Duration::from_secs(timeout_secs), cmd.output())
        .await
        .map_err(|_| anyhow!("推送超时（{timeout_secs} 秒），进程已终止"))?
        .context("启动 git push 失败（没找到 git 命令）")?;
    if !output.status.success() {
        let mut detail = String::from_utf8_lossy(&output.stderr).trim().to_string();
        if detail.is_empty() {
            detail = String::from_utf8_lossy(&output.stdout).trim().to_string();
        }
        let mut detail = detail.lines().take(6).collect::<Vec<_>>().join("\n");
        if detail.is_empty() {
            detail = "git push 失败（没有输出）".to_string();
        }
        bail!("推送失败：{detail}");
    }
    Ok(PushOutcome {
        branch,
        remote,
        upstream_branch: upstream,
        pushed,
    })
}

/// 列出项目目录里所有改动（含未跟踪）。
///
/// 子模块默认按仓库配置算（和 git 行为一致），但只要有**一个**子模块处于
/// 「工作区目录还在、`.git` 指过去的仓库打不开」的半装状态，整个状态计算就会
/// 失败、一条改动都拿不到——改动页 500、`/commit` 409 都是它导致的。
/// 因此失败后退一步：完全不进入子模块重算，至少让主仓库的改动可读可提交。
pub fn changes(dir: &Path) -> Result<Vec<GitChange>> {
    let Some(wrapper) = Repo::open(dir) else {
        return Ok(Vec::new());
    };
    let configured = gix::status::Submodule::AsConfigured { check_dirty: false };
    match collect_changes(&wrapper, dir, configured) {
        Ok(items) => Ok(items),
        Err(err) => {
            eprintln!("[git] 读到半装的子模块，改为不进入子模块重算：{err:#}");
            collect_changes(
                &wrapper,
                dir,
                gix::status::Submodule::Given {
                    ignore: gix::submodule::config::Ignore::All,
                    check_dirty: false,
                },
            )
        }
    }
}

/// 按指定的子模块策略收集一次改动；`submodules` 决定要不要钻进子模块算状态。
fn collect_changes(
    wrapper: &Repo,
    dir: &Path,
    submodules: gix::status::Submodule,
) -> Result<Vec<GitChange>> {
    let platform = wrapper
        .repo
        .status(gix::progress::Discard)
        .context("读取 git 状态失败")?;
    let items = platform
        .index_worktree_submodules(submodules)
        .into_iter(Vec::<BString>::new())
        .context("读取 git 状态失败")?;

    let mut found: BTreeMap<String, GitChange> = BTreeMap::new();
    for item in items {
        let item = item.context("读取 git 状态失败")?;
        match item {
            gix::status::Item::IndexWorktree(inner) => match inner {
                gix::status::index_worktree::Item::Modification {
                    rela_path, status, ..
                } => {
                    let Some((code, label, _)) = classify(&status) else {
                        continue;
                    };
                    let Some(local) = wrapper.local_path(&rela_path.to_string()) else {
                        continue;
                    };
                    if skip(&local) {
                        continue;
                    }
                    found.insert(
                        local.clone(),
                        GitChange {
                            path: local,
                            status: code.to_string(),
                            label: label.to_string(),
                            untracked: false,
                        },
                    );
                }
                gix::status::index_worktree::Item::DirectoryContents { entry, .. } => {
                    if entry.status != gix::dir::entry::Status::Untracked {
                        continue;
                    }
                    let Some(local) = wrapper.local_path(&entry.rela_path.to_string()) else {
                        continue;
                    };
                    if skip(&local) {
                        continue;
                    }
                    // git 对整个未跟踪目录只报一条目录记录；展开成里面的具体文件，
                    // 每条才能点击预览对比。展开结果为空（空目录）时保留目录条目。
                    let absolute = dir.join(&local);
                    let mut expanded = Vec::new();
                    if absolute.is_dir() {
                        expand_untracked_dir(&absolute, &local, &mut expanded);
                    }
                    if expanded.is_empty() {
                        found.insert(
                            local.clone(),
                            GitChange {
                                path: local,
                                status: "??".to_string(),
                                label: "新增".to_string(),
                                untracked: true,
                            },
                        );
                    } else {
                        for file in expanded {
                            if skip(&file) {
                                continue;
                            }
                            found.insert(
                                file.clone(),
                                GitChange {
                                    path: file,
                                    status: "??".to_string(),
                                    label: "新增".to_string(),
                                    untracked: true,
                                },
                            );
                        }
                    }
                }
                _ => {}
            },
            gix::status::Item::TreeIndex(change) => {
                let (code, label) = staged_label(&change);
                let Some(local) = wrapper.local_path(&change.location().to_string()) else {
                    continue;
                };
                if skip(&local) {
                    continue;
                }
                found.entry(local.clone()).or_insert(GitChange {
                    path: local,
                    status: code.to_string(),
                    label: label.to_string(),
                    untracked: false,
                });
            }
        }
    }
    Ok(found.into_values().collect())
}

/// 调度器自己的数据目录不算项目改动。
fn skip(local: &str) -> bool {
    local.is_empty() || local == ".ai-team" || local.starts_with(".ai-team/")
}

/// 展开未跟踪目录时跳过的依赖/构建目录（通常体积巨大且不是有效改动）。
const SKIP_DIRS: &[&str] = &[
    "node_modules",
    "target",
    "dist",
    "build",
    "out",
    "__pycache__",
    ".venv",
    "venv",
];

/// 递归收集未跟踪目录里的所有文件（相对项目目录、正斜杠）。
/// 忽略隐藏条目与 `SKIP_DIRS`，上限 500 个，避免巨型目录刷屏。
fn expand_untracked_dir(absolute: &Path, local_prefix: &str, out: &mut Vec<String>) {
    if out.len() >= 500 {
        return;
    }
    let Ok(entries) = std::fs::read_dir(absolute) else {
        return;
    };
    let mut sub_dirs = Vec::new();
    for entry in entries.flatten() {
        if out.len() >= 500 {
            return;
        }
        let name = entry.file_name().to_string_lossy().to_string();
        let Ok(meta) = entry.metadata() else { continue };
        let child = format!("{local_prefix}/{name}");
        if meta.is_dir() {
            if name.starts_with('.') || SKIP_DIRS.contains(&name.as_str()) {
                continue;
            }
            sub_dirs.push((entry.path(), child));
        } else if meta.is_file() && !name.starts_with('.') {
            out.push(child);
        }
    }
    for (path, child) in sub_dirs {
        expand_untracked_dir(&path, &child, out);
        if out.len() >= 500 {
            return;
        }
    }
}

/// 索引 → 工作区的状态归类。
fn classify(
    status: &gix::status::plumbing::index_as_worktree::EntryStatus<(), gix::submodule::Status>,
) -> Option<(&'static str, &'static str, bool)> {
    use gix::status::plumbing::index_as_worktree::{Change, EntryStatus};
    match status {
        EntryStatus::Change(Change::Removed) => Some(("D", "删除", false)),
        EntryStatus::Change(Change::Modification { .. }) => Some(("M", "修改", false)),
        EntryStatus::Change(Change::Type { .. }) => Some(("M", "修改", false)),
        EntryStatus::Change(Change::SubmoduleModification(_)) => Some(("M", "修改", false)),
        _ => None,
    }
}

/// HEAD → 索引（已暂存）的改动归类。
fn staged_label(change: &gix::diff::index::ChangeRef<'_, '_>) -> (&'static str, &'static str) {
    use gix::diff::index::ChangeRef;
    match change {
        ChangeRef::Addition { .. } => ("A", "新增"),
        ChangeRef::Deletion { .. } => ("D", "删除"),
        ChangeRef::Modification { .. } => ("M", "修改"),
        ChangeRef::Rewrite { .. } => ("R", "重命名"),
    }
}

/// 取单个文件的逐行 diff；未跟踪文件没有历史版本，等价于全文新增。
pub fn file_diff(dir: &Path, relative: &str, max_lines: usize) -> Result<(Vec<DiffLine>, bool)> {
    let rel = safe_relative(relative)?;
    let rel_text = rel.to_string_lossy().replace('\\', "/");
    let Some(wrapper) = Repo::open(dir) else {
        bail!("项目目录不是 git 仓库：{}", dir.display());
    };

    let abs = dir.join(&rel);
    let new_bytes = std::fs::read(&abs).unwrap_or_default();
    let old = head_blob(&wrapper, &wrapper.repo_path(&rel_text)).unwrap_or_default();

    if old.as_bytes().contains(&0) || new_bytes.contains(&0) {
        return Ok((
            vec![DiffLine {
                op: "ctx",
                text: "（二进制文件，不显示内容差异）".to_string(),
            }],
            false,
        ));
    }

    let new_text = String::from_utf8_lossy(&new_bytes).to_string();
    let diff = TextDiff::from_lines(&old, &new_text);
    let mut lines = Vec::new();
    let mut truncated = false;
    for change in diff.iter_all_changes() {
        if lines.len() >= max_lines {
            truncated = true;
            break;
        }
        let op = match change.tag() {
            ChangeTag::Insert => "add",
            ChangeTag::Delete => "del",
            ChangeTag::Equal => "ctx",
        };
        lines.push(DiffLine {
            op,
            text: change.value().trim_end_matches(['\n', '\r']).to_string(),
        });
    }
    if lines.is_empty() {
        lines.push(DiffLine {
            op: "ctx",
            text: "（没有可显示的改动）".to_string(),
        });
    }
    Ok((lines, truncated))
}

/// 从 HEAD 的树里取指定文件的内容（旧版本）。
fn head_blob(wrapper: &Repo, repo_path: &str) -> Option<String> {
    let tree = wrapper.repo.head_tree().ok()?;
    let entry = tree.lookup_entry_by_path(repo_path).ok()??;
    let blob = entry.object().ok()?.into_blob();
    Some(String::from_utf8_lossy(&blob.data).to_string())
}

fn relative_prefix(workdir: &Path, dir: &Path) -> String {
    let workdir = std::fs::canonicalize(workdir).unwrap_or_else(|_| workdir.to_path_buf());
    let dir = std::fs::canonicalize(dir).unwrap_or_else(|_| dir.to_path_buf());
    dir.strip_prefix(&workdir)
        .map(|part| part.to_string_lossy().replace('\\', "/"))
        .unwrap_or_default()
}

/// 把用户传的相对路径收敛成安全的相对路径。
fn safe_relative(relative: &str) -> Result<PathBuf> {
    let rel = Path::new(relative);
    if rel.is_absolute()
        || rel
            .components()
            .any(|part| matches!(part, std::path::Component::ParentDir))
    {
        bail!("非法的文件路径：{relative}");
    }
    if relative.trim().is_empty() {
        bail!("缺少文件路径");
    }
    Ok(rel.to_path_buf())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn rejects_paths_outside_project() {
        assert!(safe_relative("../secret.txt").is_err());
        assert!(safe_relative("C:/Windows/win.ini").is_err());
        assert!(safe_relative("").is_err());
        assert!(safe_relative("src/app.ts").is_ok());
    }

    #[test]
    fn diff_lines_cover_add_del_and_context() {
        let old = "a\nb\nc\n";
        let new = "a\nB\nc\nd\n";
        let diff = TextDiff::from_lines(old, new);
        let ops: Vec<&str> = diff
            .iter_all_changes()
            .map(|c| match c.tag() {
                ChangeTag::Insert => "add",
                ChangeTag::Delete => "del",
                ChangeTag::Equal => "ctx",
            })
            .collect();
        assert!(ops.contains(&"add"));
        assert!(ops.contains(&"del"));
        assert!(ops.contains(&"ctx"));
    }

    /// 用本仓库自己（cargo test 的 cwd 是 backend/，上级就是仓库根）冒烟：
    /// 分支列表、当前分支、提交预览必须能读出来；没有仓库时跳过。
    #[test]
    fn branches_and_commits_read_real_repo() {
        let dir = Path::new("..");
        if !is_repo(dir) {
            return;
        }
        let info = branches(dir).expect("分支列表");
        assert!(!info.branches.is_empty(), "至少要有本地分支");
        let current = info.current.clone().unwrap_or_default();
        let commits = branch_commits(dir, &current, 5).expect("提交预览");
        assert!(!commits.commits.is_empty(), "当前分支至少有一条提交");
        assert!(commits.commits.len() <= 5);
        // 不存在的分支要报错，而不是给出空结果。
        assert!(branch_commits(dir, "no-such-branch-xyz", 5).is_err());
        // 非法分支名要被拦住。
        assert!(branch_commits(dir, "../escape", 5).is_err());
    }
}
