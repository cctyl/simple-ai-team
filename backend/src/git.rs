//! 项目目录的 git 查询（只读），全部在进程内完成：
//! 状态用 `gix`（gitoxide），行级 diff 用 `similar`，不启动任何子进程。
//!
//! 只读，不做 add/commit/reset；路径一律按项目目录解析，拒绝 `..` 和绝对路径。

use anyhow::{Context, Result, bail};
use gix::bstr::BString;
use serde::Serialize;
use similar::{ChangeTag, TextDiff};
use std::collections::BTreeMap;
use std::path::{Path, PathBuf};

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

/// 列出项目目录里所有改动（含未跟踪）。
pub fn changes(dir: &Path) -> Result<Vec<GitChange>> {
    let Some(wrapper) = Repo::open(dir) else {
        return Ok(Vec::new());
    };
    let platform = wrapper
        .repo
        .status(gix::progress::Discard)
        .context("读取 git 状态失败")?;
    let items = platform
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
}
