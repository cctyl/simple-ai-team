//! 任务工作区：目录约定 + 产物校验（文件即事实）。

use crate::state::TaskState;
use anyhow::{Context, Result, bail};
use chrono::Local;
use std::path::{Path, PathBuf};
use std::process::Command;

pub const DIRS: [&str; 5] = ["input", "docs", "code", "report", "logs"];

#[derive(Debug, Clone)]
pub struct TaskWorkspace {
    pub task_id: String,
    pub root: PathBuf,
}

#[derive(Debug, Clone, Default)]
pub struct DocsValidation {
    pub missing: Vec<String>,
    pub too_short: Vec<String>,
    pub ac_count: usize,
    pub ok: bool,
}

impl DocsValidation {
    pub fn describe(&self) -> String {
        let mut parts = Vec::new();
        if !self.missing.is_empty() {
            parts.push(format!("缺失：{}", self.missing.join("、")));
        }
        if !self.too_short.is_empty() {
            parts.push(format!("内容过短：{}", self.too_short.join("、")));
        }
        if self.ac_count == 0 {
            parts.push("ACCEPTANCE.md 里没有 AC 编号".to_string());
        }
        if parts.is_empty() {
            format!("三份文档齐备，AC 共 {} 条", self.ac_count)
        } else {
            parts.join("；")
        }
    }
}

impl TaskWorkspace {
    pub fn create(base: &Path, title_hint: Option<&str>) -> Result<Self> {
        std::fs::create_dir_all(base)
            .with_context(|| format!("创建工作区根目录失败：{}", base.display()))?;

        let stamp = Local::now().format("%Y%m%d-%H%M%S").to_string();
        // 用 create_dir 的原子性占位，而不是先 exists() 再 create_dir_all：
        // 后者在两次创建并发时会同时通过存在性检查、选中同一个目录，
        // 导致两个会话共用 state.json 并互相清空 chat.jsonl。
        let mut seq = 1u32;
        let (task_id, root) = loop {
            let task_id = if seq == 1 {
                format!("task-{stamp}")
            } else {
                format!("task-{stamp}-{seq}")
            };
            let root = base.join(&task_id);
            match std::fs::create_dir(&root) {
                Ok(()) => break (task_id, root),
                Err(err) if err.kind() == std::io::ErrorKind::AlreadyExists => {
                    seq += 1;
                    if seq > 999 {
                        bail!("同一秒内创建的任务过多，请稍后再试");
                    }
                }
                Err(err) => bail!("创建任务目录失败：{}（{err}）", root.display()),
            }
        };

        for dir in DIRS {
            std::fs::create_dir_all(root.join(dir))
                .with_context(|| format!("创建任务子目录失败：{}", root.join(dir).display()))?;
        }
        // 新任务按项目/迭代布局存放当前 REQ；旧任务仍然走 docs/ 兼容分支。
        std::fs::create_dir_all(root.join("docs/iterations/REQ-001")).with_context(|| {
            format!(
                "创建迭代文档目录失败：{}",
                root.join("docs/iterations/REQ-001").display()
            )
        })?;
        std::fs::create_dir_all(root.join("report/iterations/REQ-001")).with_context(|| {
            format!(
                "创建迭代报告目录失败：{}",
                root.join("report/iterations/REQ-001").display()
            )
        })?;

        let ws = Self { task_id, root };
        if let Some(title) = title_hint {
            std::fs::write(ws.root.join("logs/task.txt"), format!("{title}\n"))?;
        }
        Ok(ws)
    }

    pub fn open(base: &Path, task_id: &str) -> Result<Self> {
        // 只允许直接子目录名，防止 ../ 之类的路径穿越读到工作区外。
        if task_id.is_empty()
            || task_id.contains('/')
            || task_id.contains('\\')
            || task_id.contains("..")
        {
            bail!("非法的任务 ID：{task_id}");
        }
        let root = base.join(task_id);
        if !root.join("state.json").is_file() {
            bail!(
                "找不到任务 {task_id}（缺少 {}）",
                root.join("state.json").display()
            );
        }
        Ok(Self {
            task_id: task_id.to_string(),
            root,
        })
    }

    /// 列出工作区下所有任务（按修改时间倒序）。
    pub fn list(base: &Path) -> Result<Vec<Self>> {
        if !base.is_dir() {
            return Ok(Vec::new());
        }
        let mut tasks = Vec::new();
        for entry in std::fs::read_dir(base)
            .with_context(|| format!("读取工作区失败：{}", base.display()))?
        {
            let entry = entry?;
            if !entry.file_type()?.is_dir() {
                continue;
            }
            let root = entry.path();
            if !root.join("state.json").is_file() {
                continue;
            }
            let task_id = entry.file_name().to_string_lossy().to_string();
            tasks.push(Self { task_id, root });
        }
        tasks.sort_by(|a, b| {
            let ta = a.state_path().metadata().and_then(|m| m.modified()).ok();
            let tb = b.state_path().metadata().and_then(|m| m.modified()).ok();
            tb.cmp(&ta)
        });
        Ok(tasks)
    }

    pub fn latest(base: &Path) -> Result<Self> {
        Self::list(base)?
            .into_iter()
            .next()
            .with_context(|| format!("工作区里还没有任何任务：{}", base.display()))
    }

    pub fn state_path(&self) -> PathBuf {
        self.root.join("state.json")
    }

    pub fn input_path(&self) -> PathBuf {
        self.root.join("input/REQUIREMENT.md")
    }

    /// 当前活动迭代 ID。旧任务没有 project 字段时回退为 REQ-001。
    pub fn active_iteration_id(&self) -> String {
        TaskState::load(&self.state_path())
            .ok()
            .and_then(|state| state.project.active_iteration_id)
            .unwrap_or_else(|| "REQ-001".to_string())
    }

    /// 当前迭代的文档目录。新任务在 `docs/iterations/REQ-00x/`，
    /// 旧任务没有该目录时退回 `docs/`，保证旧任务不需要搬迁。
    pub fn docs_dir(&self) -> PathBuf {
        self.root.join(self.docs_relative())
    }

    pub fn docs_relative(&self) -> String {
        let relative = format!("docs/iterations/{}", self.active_iteration_id());
        if self.root.join(&relative).is_dir() {
            relative
        } else {
            "docs".to_string()
        }
    }

    /// 为下一轮需求创建独立文档目录，旧迭代目录不覆盖。
    pub fn create_iteration_dir(&self, iteration_id: &str) -> Result<PathBuf> {
        let dir = self.root.join("docs/iterations").join(iteration_id);
        std::fs::create_dir_all(&dir)
            .with_context(|| format!("创建迭代文档目录失败：{}", dir.display()))?;
        let report_dir = self.root.join("report/iterations").join(iteration_id);
        std::fs::create_dir_all(&report_dir)
            .with_context(|| format!("创建迭代报告目录失败：{}", report_dir.display()))?;
        Ok(dir)
    }

    /// 当前 REQ 的审查/交付报告目录。旧任务没有嵌套目录时回退到 `report/`。
    pub fn report_relative(&self) -> String {
        let archive = format!("report/iterations/{}", self.active_iteration_id());
        if self.root.join(&archive).is_dir() {
            archive
        } else if self.active_iteration_id() == "REQ-001" {
            "report".to_string()
        } else {
            archive
        }
    }

    pub fn report_dir(&self) -> PathBuf {
        self.root.join(self.report_relative())
    }

    pub fn ensure_report_dir(&self) -> Result<PathBuf> {
        let dir = self.report_dir();
        std::fs::create_dir_all(&dir)
            .with_context(|| format!("创建迭代报告目录失败：{}", dir.display()))?;
        Ok(dir)
    }

    /// 已验收的历史需求 AC，作为当前 REQ 的回归清单。
    /// 只列出已交付/已验收的旧迭代，不把当前需求混进去。
    pub fn regression_context(&self) -> String {
        let Ok(state) = TaskState::load(&self.state_path()) else {
            return "无历史需求。".to_string();
        };
        let active_id = state.project.active_iteration_id.as_deref();
        let mut lines = Vec::new();
        for iteration in &state.project.iterations {
            if Some(iteration.id.as_str()) == active_id {
                continue;
            }
            if !matches!(
                iteration.status,
                crate::state::StageStatus::Accepted | crate::state::StageStatus::Delivered
            ) {
                continue;
            }
            let docs_dir = if iteration.docs_dir.is_empty() {
                "docs".to_string()
            } else {
                iteration.docs_dir.clone()
            };
            let acceptance = self.root.join(&docs_dir).join("ACCEPTANCE.md");
            if !acceptance.is_file() {
                continue;
            }
            lines.push(format!(
                "- {}「{}」：`{docs_dir}/ACCEPTANCE.md`",
                iteration.id, iteration.title
            ));
        }
        if lines.is_empty() {
            "无历史需求。".to_string()
        } else {
            lines.join("\n")
        }
    }

    /// 读取最近的动作时间线，给“开发中在线问答”提供当前进度。
    pub fn recent_timeline(&self, max_lines: usize) -> String {
        let path = self.logs_dir().join("timeline.md");
        let Ok(text) = std::fs::read_to_string(path) else {
            return "暂无进度记录。".to_string();
        };
        let lines: Vec<&str> = text
            .lines()
            .filter(|line| !line.trim().is_empty())
            .collect();
        if lines.is_empty() {
            return "暂无进度记录。".to_string();
        }
        let start = lines.len().saturating_sub(max_lines);
        lines[start..].join("\n")
    }

    pub fn requirement_doc(&self) -> PathBuf {
        self.docs_dir().join("REQUIREMENT.md")
    }

    pub fn acceptance_doc(&self) -> PathBuf {
        self.docs_dir().join("ACCEPTANCE.md")
    }

    pub fn handoff_doc(&self) -> PathBuf {
        self.docs_dir().join("HANDOFF.md")
    }

    pub fn code_dir(&self) -> PathBuf {
        self.root.join("code")
    }

    pub fn dev_report(&self) -> PathBuf {
        self.root.join("report/REPORT.md")
    }

    /// 当前 REQ 的开发报告归档；同一 REQ 返工会覆盖为最新版。
    pub fn dev_report_archive_path(&self) -> PathBuf {
        self.report_dir().join("REPORT.md")
    }

    pub fn changelog_path(&self) -> PathBuf {
        self.root.join("docs/CHANGELOG.md")
    }

    /// 变更单目录：每次 Patch/Ops 都留一份可追溯记录。
    pub fn changes_dir(&self) -> PathBuf {
        self.root.join("changes")
    }

    pub fn change_path(&self, id: &str) -> PathBuf {
        self.changes_dir().join(format!("{id}.md"))
    }

    /// 补丁开发报告单独归档，不覆盖原 REQ 的 REPORT.md。
    pub fn change_report_path(&self, id: &str) -> PathBuf {
        self.root.join("report/changes").join(format!("{id}.md"))
    }

    /// 执行受控 git 提交：只允许交付相关路径，不 push、不 force。
    ///
    /// 任务目录第一次提交时自动 `git init`，并使用本次命令的临时身份，
    /// 不修改用户的全局 git 配置。
    pub fn commit_delivery(&self, change_id: &str, title: &str) -> Result<String> {
        if !self.root.join(".git").is_dir() {
            let status = Command::new("git")
                .arg("-C")
                .arg(&self.root)
                .args(["init", "-q"])
                .status()
                .with_context(|| "执行 git init 失败")?;
            if !status.success() {
                bail!("git init 失败");
            }
        }

        let allowed = ["README.md", "docs", "code", "changes", "report"];
        let mut paths = Vec::new();
        for path in allowed {
            if self.root.join(path).exists() {
                paths.push(path);
            }
        }
        if paths.is_empty() {
            bail!("没有可提交的交付文件");
        }

        let mut add = Command::new("git");
        add.arg("-C").arg(&self.root).arg("add").arg("--");
        add.args(&paths);
        let status = add.status().with_context(|| "执行 git add 失败")?;
        if !status.success() {
            bail!("git add 失败");
        }

        let cached = Command::new("git")
            .arg("-C")
            .arg(&self.root)
            .args(["diff", "--cached", "--quiet"])
            .status()
            .with_context(|| "检查 git 暂存区失败")?;
        if cached.success() {
            bail!("没有可提交的改动");
        }

        let message = format!("{change_id}: {title}");
        let status = Command::new("git")
            .args([
                "-c",
                "user.name=AI Team",
                "-c",
                "user.email=ai-team@local",
                "-C",
            ])
            .arg(&self.root)
            .args(["commit", "-q", "-m", &message])
            .status()
            .with_context(|| "执行 git commit 失败")?;
        if !status.success() {
            bail!("git commit 失败");
        }

        let output = Command::new("git")
            .arg("-C")
            .arg(&self.root)
            .args(["rev-parse", "--short", "HEAD"])
            .output()
            .with_context(|| "读取 commit hash 失败")?;
        if !output.status.success() {
            bail!("读取 commit hash 失败");
        }
        Ok(String::from_utf8_lossy(&output.stdout).trim().to_string())
    }

    /// 追加一条已验收记录；同一个 REQ 重复验收时保持幂等。
    pub fn append_changelog(&self, iteration_id: &str, entry: &str) -> Result<()> {
        let path = self.changelog_path();
        if let Some(parent) = path.parent() {
            std::fs::create_dir_all(parent)
                .with_context(|| format!("创建变更记录目录失败：{}", parent.display()))?;
        }
        let mut content = std::fs::read_to_string(&path).unwrap_or_default();
        let marker = format!("## {iteration_id}");
        if content
            .lines()
            .any(|line| line.trim_start().starts_with(&marker))
        {
            return Ok(());
        }
        if content.trim().is_empty() {
            content.push_str("# 变更记录\n\n每个已验收需求追加一条，旧记录不修改。\n\n");
        } else {
            if !content.ends_with('\n') {
                content.push('\n');
            }
            if !content.ends_with("\n\n") {
                content.push('\n');
            }
        }
        content.push_str(entry.trim());
        content.push('\n');
        std::fs::write(&path, content).with_context(|| format!("写入 {} 失败", path.display()))?;
        Ok(())
    }

    pub fn review_relative(&self, round: u32) -> String {
        format!("{}/REVIEW-{round}.md", self.report_relative())
    }

    pub fn review_path(&self, round: u32) -> PathBuf {
        self.root.join(self.review_relative(round))
    }

    pub fn delivery_path(&self) -> PathBuf {
        self.report_dir().join("DELIVERY.md")
    }

    pub fn logs_dir(&self) -> PathBuf {
        self.root.join("logs")
    }

    pub fn timeline_path(&self) -> PathBuf {
        self.root.join("logs/timeline.md")
    }

    pub fn display_root(&self) -> String {
        self.root.display().to_string()
    }

    /// 把 state/artifacts 里的绝对路径转成适合展示的任务相对路径。
    /// Windows 盘符大小写不敏感；任务根目录可能是相对路径，因此再按已知子目录兜底。
    pub fn relative_display(&self, path: &str) -> String {
        let path = path.replace('\\', "/");
        let root = self.display_root().replace('\\', "/") + "/";
        let lower_path = path.to_lowercase();
        let lower_root = root.to_lowercase();
        if lower_path.starts_with(&lower_root) {
            return path[lower_root.len()..].to_string();
        }
        for marker in ["/report/", "/docs/", "/code/", "/logs/", "/input/"] {
            if let Some(index) = lower_path.find(marker) {
                return path[index + 1..].to_string();
            }
        }
        path
    }

    pub fn chat_path(&self) -> PathBuf {
        self.root.join("chat.jsonl")
    }

    /// 从 `docs/ACCEPTANCE.md` 解析 AC 清单，供验收打回时勾选具体项。
    pub fn acceptance_items(&self) -> Vec<AcceptanceItem> {
        parse_acceptance_items(&self.acceptance_doc())
    }

    /// 当前 REQ 下一个可用的检查报告编号：扫描该 REQ 报告目录，取最大值 +1。
    ///
    /// 不依赖打回次数，所以用户验收打回不会覆盖上一份 PM 检查报告。
    pub fn next_review_round(&self) -> u32 {
        let mut max = 0u32;
        if let Ok(entries) = std::fs::read_dir(self.report_dir()) {
            for entry in entries.flatten() {
                let name = entry.file_name().to_string_lossy().to_string();
                let Some(number) = name
                    .strip_prefix("REVIEW-")
                    .and_then(|rest| rest.strip_suffix(".md"))
                else {
                    continue;
                };
                if let Ok(number) = number.parse::<u32>() {
                    max = max.max(number);
                }
            }
        }
        max + 1
    }

    /// 列出任务内可预览的文件（docs / report / code / logs / input）。
    pub fn file_entries(&self) -> Vec<FileEntry> {
        let mut entries = Vec::new();
        for sub in ["input", "docs", "report", "code", "changes", "logs"] {
            collect_entries(&self.root.join(sub), &self.root, 0, &mut entries);
        }
        entries.sort_by(|a, b| a.path.cmp(&b.path));
        entries
    }

    /// 读取任务内的文本文件；拒绝越界路径。返回（内容，是否被截断）。
    pub fn read_text_file(&self, relative: &str, max_bytes: usize) -> Result<(String, bool)> {
        let path = self.resolve_inside(relative)?;
        if !path.is_file() {
            bail!("文件不存在：{relative}");
        }
        let meta = std::fs::metadata(&path)
            .with_context(|| format!("读取文件信息失败：{}", path.display()))?;
        let mut truncated = false;
        let bytes =
            std::fs::read(&path).with_context(|| format!("读取文件失败：{}", path.display()))?;
        let slice = if bytes.len() > max_bytes {
            truncated = true;
            &bytes[..max_bytes]
        } else {
            &bytes[..]
        };
        let text = String::from_utf8_lossy(slice).to_string();
        let _ = meta;
        Ok((text, truncated))
    }

    /// 把任务内相对路径解析成绝对路径，并确保没有跳出任务目录。
    pub fn resolve_inside(&self, relative: &str) -> Result<PathBuf> {
        let rel = Path::new(relative);
        if rel.is_absolute()
            || rel
                .components()
                .any(|part| matches!(part, std::path::Component::ParentDir))
        {
            bail!("非法的文件路径：{relative}");
        }
        let root = std::fs::canonicalize(&self.root)
            .with_context(|| format!("任务目录不存在：{}", self.root.display()))?;
        let target = std::fs::canonicalize(self.root.join(rel))
            .with_context(|| format!("文件不存在：{relative}"))?;
        if !target.starts_with(&root) {
            bail!("非法的文件路径：{relative}");
        }
        Ok(target)
    }

    /// 写入用户原始需求。
    pub fn write_input(&self, title: &str, requirement: &str) -> Result<PathBuf> {
        let path = self.input_path();
        let content = format!(
            "# 用户原始需求\n\n- 任务标题：{title}\n- 接收时间：{}\n\n---\n\n{}\n",
            Local::now().format("%Y-%m-%d %H:%M:%S"),
            requirement.trim()
        );
        std::fs::write(&path, content)
            .with_context(|| format!("写入需求原文失败：{}", path.display()))?;
        Ok(path)
    }

    /// 校验三份文档是否齐备、是否达标。
    pub fn validate_docs(&self) -> DocsValidation {
        let mut report = DocsValidation::default();
        let dir = self.docs_relative();
        let checks = [
            (
                format!("{dir}/REQUIREMENT.md"),
                self.requirement_doc(),
                80usize,
            ),
            (
                format!("{dir}/ACCEPTANCE.md"),
                self.acceptance_doc(),
                80usize,
            ),
            (format!("{dir}/HANDOFF.md"), self.handoff_doc(), 80usize),
        ];
        for (name, path, min_bytes) in checks {
            match std::fs::metadata(&path) {
                Ok(meta) if meta.is_file() => {
                    if meta.len() < min_bytes as u64 {
                        report.too_short.push(name.to_string());
                    }
                }
                _ => report.missing.push(name.to_string()),
            }
        }

        report.ac_count = count_ac_items(&self.acceptance_doc());
        report.ok = report.missing.is_empty() && report.too_short.is_empty() && report.ac_count > 0;
        report
    }

    /// 代码目录概况：文件数与总字节数，用于交付摘要。
    pub fn code_summary(&self) -> CodeSummary {
        let mut summary = CodeSummary::default();
        let root = self.code_dir();
        collect_files(&root, &root, 0, &mut summary);
        summary
    }
}

#[derive(Debug, Clone, Default)]
pub struct CodeSummary {
    pub files: usize,
    pub bytes: u64,
    pub sample: Vec<String>,
}

#[derive(Debug, Clone, serde::Serialize)]
#[serde(rename_all = "camelCase")]
pub struct FileEntry {
    pub path: String,
    pub size: u64,
}

#[derive(Debug, Clone, serde::Serialize)]
#[serde(rename_all = "camelCase")]
pub struct AcceptanceItem {
    pub id: String,
    pub text: String,
}

fn collect_entries(dir: &Path, root: &Path, depth: usize, out: &mut Vec<FileEntry>) {
    if depth > 6 {
        return;
    }
    let Ok(entries) = std::fs::read_dir(dir) else {
        return;
    };
    for entry in entries.flatten() {
        let path = entry.path();
        let name = entry.file_name().to_string_lossy().to_string();
        if matches!(
            name.as_str(),
            "node_modules" | ".git" | "target" | ".venv" | "__pycache__" | "dist"
        ) {
            continue;
        }
        let Ok(ft) = entry.file_type() else { continue };
        if ft.is_dir() {
            collect_entries(&path, root, depth + 1, out);
        } else if ft.is_file() {
            let Ok(rel) = path.strip_prefix(root) else {
                continue;
            };
            let size = entry.metadata().map(|m| m.len()).unwrap_or(0);
            // 调度器内部数据不展示：state.json、聊天原文、事件流、提示词存档、stderr。
            let rel_text = rel.display().to_string().replace('\\', "/");
            if rel_text == "state.json"
                || rel_text == "chat.jsonl"
                || name.ends_with(".jsonl")
                || name.ends_with(".prompt.md")
                || name.ends_with(".stderr.log")
                // 根目录 REPORT/DELIVERY 是当前工作副本和兼容副本；
                // 页面只展示 report/iterations/<REQ>/ 下的正式归档。
                || rel_text == "report/REPORT.md"
                || rel_text == "report/DELIVERY.md"
            {
                continue;
            }
            out.push(FileEntry {
                path: rel_text,
                size,
            });
        }
    }
}

fn collect_files(dir: &Path, root: &Path, depth: usize, summary: &mut CodeSummary) {
    if depth > 5 {
        return;
    }
    let Ok(entries) = std::fs::read_dir(dir) else {
        return;
    };
    for entry in entries.flatten() {
        let path = entry.path();
        let name = entry.file_name().to_string_lossy().to_string();
        if matches!(
            name.as_str(),
            "node_modules" | ".git" | "dist" | "target" | ".venv" | "__pycache__"
        ) {
            continue;
        }
        let Ok(ft) = entry.file_type() else { continue };
        if ft.is_dir() {
            collect_files(&path, root, depth + 1, summary);
        } else if ft.is_file() {
            summary.files += 1;
            if let Ok(meta) = entry.metadata() {
                summary.bytes += meta.len();
            }
            if summary.sample.len() < 12 {
                // 相对 code/ 根目录展示，嵌套文件才不会只剩文件名。
                if let Ok(rel) = path.strip_prefix(root) {
                    summary.sample.push(rel.display().to_string());
                }
            }
        }
    }
}

/// 统计 ACCEPTANCE.md 里的 AC 编号条目（如 `- AC-3：...`）。
pub fn count_ac_items(path: &Path) -> usize {
    let Ok(text) = std::fs::read_to_string(path) else {
        return 0;
    };
    let mut count = 0;
    let mut seen = Vec::new();
    for line in text.lines() {
        let trimmed = line.trim_start_matches(['-', '*', '|', ' ', '\t']);
        if !trimmed.to_ascii_uppercase().starts_with("AC-") {
            continue;
        }
        let number: String = trimmed[3..]
            .chars()
            .take_while(|c| c.is_ascii_digit())
            .collect();
        if number.is_empty() {
            continue;
        }
        if !seen.contains(&number) {
            seen.push(number);
            count += 1;
        }
    }
    count
}

pub fn file_is_non_empty(path: &Path, min_bytes: u64) -> bool {
    std::fs::metadata(path)
        .map(|m| m.is_file() && m.len() >= min_bytes)
        .unwrap_or(false)
}

/// 从验收标准里提取 `AC-<数字>` 条目，支持列表和表格两种写法。
fn parse_acceptance_items(path: &Path) -> Vec<AcceptanceItem> {
    let Ok(text) = std::fs::read_to_string(path) else {
        return Vec::new();
    };
    let mut items: Vec<AcceptanceItem> = Vec::new();
    for line in text.lines() {
        let trimmed = line
            .trim()
            .trim_start_matches(['-', '*', '|', ' ', '\t'])
            .trim();
        let upper = trimmed.to_ascii_uppercase();
        let Some(rest) = upper.strip_prefix("AC-") else {
            continue;
        };
        let number: String = rest.chars().take_while(|c| c.is_ascii_digit()).collect();
        if number.is_empty() {
            continue;
        }
        let id = format!("AC-{number}");
        if items.iter().any(|item| item.id.eq_ignore_ascii_case(&id)) {
            continue;
        }
        let text = trimmed
            .get(3 + number.len()..)
            .unwrap_or("")
            .trim()
            .trim_start_matches([':', '：', '|'])
            .trim()
            .trim_end_matches('|')
            .trim()
            .to_string();
        items.push(AcceptanceItem { id, text });
    }
    items
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn counts_unique_ac_numbers() {
        let dir = std::env::temp_dir().join(format!("ai-team-test-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let file = dir.join("ACCEPTANCE.md");
        std::fs::write(
            &file,
            "- AC-1：xxx\n- AC-2：yyy\n* AC-2：重复\n| AC-3 | zzz |\n无编号 AC 行\n",
        )
        .unwrap();
        assert_eq!(count_ac_items(&file), 3);
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn concurrent_create_gets_distinct_task_dirs() {
        let base = std::env::temp_dir().join(format!("ai-team-race-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&base);
        std::fs::create_dir_all(&base).unwrap();

        let mut handles = Vec::new();
        for _ in 0..8 {
            let base = base.clone();
            handles.push(std::thread::spawn(move || {
                TaskWorkspace::create(&base, None).unwrap().task_id
            }));
        }
        let ids: Vec<String> = handles.into_iter().map(|h| h.join().unwrap()).collect();
        let unique: std::collections::HashSet<&String> = ids.iter().collect();
        assert_eq!(
            unique.len(),
            ids.len(),
            "并发创建出现了重复任务 ID：{ids:?}"
        );
        for id in &ids {
            assert!(base.join(id).join("docs/iterations/REQ-001").is_dir());
        }
        let _ = std::fs::remove_dir_all(&base);
    }

    #[test]
    fn new_task_uses_iteration_docs_dir() {
        let base = std::env::temp_dir().join(format!("ai-team-create-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&base);
        let ws = TaskWorkspace::create(&base, Some("test")).unwrap();
        assert_eq!(ws.docs_relative(), "docs/iterations/REQ-001");
        assert!(ws.docs_dir().is_dir());
        assert_eq!(ws.report_relative(), "report/iterations/REQ-001");
        assert!(ws.report_dir().is_dir());
        assert!(
            ws.review_path(1)
                .ends_with("report/iterations/REQ-001/REVIEW-1.md")
        );
        let mixed = format!(
            "{}/report/iterations/REQ-001/REVIEW-1.md",
            ws.root.display().to_string().replace('\\', "/")
        );
        assert_eq!(
            ws.relative_display(&mixed),
            "report/iterations/REQ-001/REVIEW-1.md"
        );
        let lower_drive = format!("{}{}", &mixed[..1].to_lowercase(), &mixed[1..]);
        assert_eq!(
            ws.relative_display(&lower_drive),
            "report/iterations/REQ-001/REVIEW-1.md"
        );
        assert_eq!(
            ws.relative_display("C:/other/report/iterations/REQ-001/REVIEW-1.md"),
            "report/iterations/REQ-001/REVIEW-1.md"
        );
        let _ = std::fs::remove_dir_all(&base);
    }

    #[test]
    fn changelog_append_is_idempotent() {
        let base = std::env::temp_dir().join(format!("ai-team-changelog-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&base);
        let ws = TaskWorkspace::create(&base, Some("test")).unwrap();
        let entry = "## REQ-001「计数器」\n\n- 验收时间：2026-01-01 00:00:00\n";
        ws.append_changelog("REQ-001", entry).unwrap();
        ws.append_changelog("REQ-001", entry).unwrap();
        let content = std::fs::read_to_string(ws.changelog_path()).unwrap();
        assert_eq!(content.matches("## REQ-001").count(), 1);
        assert!(content.starts_with("# 变更记录"));
        ws.append_changelog("REQ-002", "## REQ-002「第二个需求」\n")
            .unwrap();
        let content = std::fs::read_to_string(ws.changelog_path()).unwrap();
        assert!(content.contains("\n\n## REQ-002「第二个需求」"));
        let _ = std::fs::remove_dir_all(&base);
    }

    #[test]
    fn commit_delivery_creates_repo_and_commits_allowed_files() {
        let base = std::env::temp_dir().join(format!("ai-team-git-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&base);
        let ws = TaskWorkspace::create(&base, Some("test")).unwrap();
        std::fs::write(ws.root.join("README.md"), "# test\n").unwrap();
        let hash = ws.commit_delivery("CHG-001", "测试提交").unwrap();
        assert!(!hash.trim().is_empty());
        assert!(ws.root.join(".git").is_dir());
        assert!(ws.commit_delivery("CHG-002", "空提交").is_err());
        let _ = std::fs::remove_dir_all(&base);
    }

    #[test]
    fn development_report_is_archived_per_iteration() {
        let base = std::env::temp_dir().join(format!("ai-team-dev-report-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&base);
        let ws = TaskWorkspace::create(&base, Some("test")).unwrap();
        assert!(
            ws.dev_report_archive_path()
                .ends_with("report/iterations/REQ-001/REPORT.md")
        );
        assert_eq!(
            ws.relative_display(&ws.dev_report_archive_path().display().to_string()),
            "report/iterations/REQ-001/REPORT.md"
        );
        let _ = std::fs::remove_dir_all(&base);
    }

    #[test]
    fn file_list_hides_working_report_and_legacy_delivery() {
        let base = std::env::temp_dir().join(format!("ai-team-file-list-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&base);
        let ws = TaskWorkspace::create(&base, Some("test")).unwrap();
        std::fs::create_dir_all(ws.root.join("report/iterations/REQ-001")).unwrap();
        std::fs::write(ws.dev_report(), "working").unwrap();
        std::fs::write(ws.root.join("report/DELIVERY.md"), "legacy").unwrap();
        std::fs::write(ws.dev_report_archive_path(), "archive").unwrap();
        std::fs::write(ws.delivery_path(), "delivery").unwrap();

        let paths: Vec<String> = ws
            .file_entries()
            .into_iter()
            .map(|file| file.path)
            .collect();
        assert!(!paths.iter().any(|path| path == "report/REPORT.md"));
        assert!(!paths.iter().any(|path| path == "report/DELIVERY.md"));
        assert!(
            paths
                .iter()
                .any(|path| path == "report/iterations/REQ-001/REPORT.md")
        );
        assert!(
            paths
                .iter()
                .any(|path| path == "report/iterations/REQ-001/DELIVERY.md")
        );
        let _ = std::fs::remove_dir_all(&base);
    }

    #[test]
    fn iteration_reports_and_delivery_are_isolated() {
        let base = std::env::temp_dir().join(format!("ai-team-report-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&base);
        let ws = TaskWorkspace::create(&base, Some("test")).unwrap();
        std::fs::write(ws.review_path(1), "req-001 review").unwrap();
        assert_eq!(ws.next_review_round(), 2);
        assert!(ws.delivery_path().ends_with("REQ-001/DELIVERY.md"));

        let mut state = TaskState::new(&ws.task_id, "第一需求", 5);
        state.transition(crate::state::StageStatus::Accepted, "验收通过");
        state.save(&ws.state_path()).unwrap();
        ws.create_iteration_dir("REQ-002").unwrap();
        state.begin_iteration(
            "第二需求",
            crate::state::IterationKind::Feature,
            "docs/iterations/REQ-002",
        );
        state.save(&ws.state_path()).unwrap();

        assert_eq!(ws.report_relative(), "report/iterations/REQ-002");
        assert_eq!(ws.next_review_round(), 1);
        assert!(
            ws.delivery_path()
                .ends_with("report/iterations/REQ-002/DELIVERY.md")
        );
        assert!(
            ws.review_path(1)
                .ends_with("report/iterations/REQ-002/REVIEW-1.md")
        );
        let _ = std::fs::remove_dir_all(&base);
    }

    #[test]
    fn regression_context_lists_only_previous_accepted_iterations() {
        let base = std::env::temp_dir().join(format!("ai-team-regression-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&base);
        let ws = TaskWorkspace::create(&base, Some("test")).unwrap();
        std::fs::write(ws.acceptance_doc(), "- AC-1：旧功能").unwrap();

        let mut state = TaskState::new(&ws.task_id, "第一需求", 5);
        state.set_docs_dir(ws.docs_relative());
        state.transition(crate::state::StageStatus::Accepted, "验收通过");
        state.save(&ws.state_path()).unwrap();

        ws.create_iteration_dir("REQ-002").unwrap();
        state.begin_iteration(
            "第二需求",
            crate::state::IterationKind::Feature,
            "docs/iterations/REQ-002",
        );
        state.save(&ws.state_path()).unwrap();
        std::fs::write(
            ws.root.join("docs/iterations/REQ-002/ACCEPTANCE.md"),
            "- AC-1：新功能",
        )
        .unwrap();

        let context = ws.regression_context();
        assert!(context.contains("REQ-001"));
        assert!(context.contains("REQ-001/ACCEPTANCE.md") || context.contains("REQ-001/"));
        assert!(!context.contains("REQ-002"));
        let _ = std::fs::remove_dir_all(&base);
    }

    #[test]
    fn parses_acceptance_items() {
        let root = std::env::temp_dir().join(format!("ai-team-accept-{}", std::process::id()));
        std::fs::create_dir_all(root.join("docs")).unwrap();
        std::fs::write(
            root.join("docs/ACCEPTANCE.md"),
            "- AC-1：输入为空时不能添加\n| AC-2 | 刷新后数据仍在 |\n* AC-2：重复\n",
        )
        .unwrap();
        let ws = TaskWorkspace {
            task_id: "test".to_string(),
            root: root.clone(),
        };
        let items = ws.acceptance_items();
        assert_eq!(items.len(), 2);
        assert_eq!(items[0].id, "AC-1");
        assert_eq!(items[0].text, "输入为空时不能添加");
        assert_eq!(items[1].id, "AC-2");
        assert_eq!(items[1].text, "刷新后数据仍在");
        let _ = std::fs::remove_dir_all(&root);
    }

    #[test]
    fn next_review_round_skips_existing_reports() {
        let root = std::env::temp_dir().join(format!("ai-team-review-{}", std::process::id()));
        std::fs::create_dir_all(root.join("report")).unwrap();
        std::fs::write(root.join("report/REVIEW-1.md"), "one").unwrap();
        std::fs::write(root.join("report/REVIEW-3.md"), "three").unwrap();
        std::fs::write(root.join("report/REVIEW-x.md"), "ignored").unwrap();
        let ws = TaskWorkspace {
            task_id: "test".to_string(),
            root: root.clone(),
        };
        assert_eq!(ws.next_review_round(), 4);
        let _ = std::fs::remove_dir_all(&root);
    }
}
