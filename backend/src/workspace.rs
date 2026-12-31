//! 任务工作区：目录约定 + 产物校验（文件即事实）。

use crate::state::TaskState;
use anyhow::{Context, Result, bail};
use chrono::Local;
use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::process::Command;
use std::time::UNIX_EPOCH;

/// 遍历项目目录时跳过的目录：版本库、会话数据、依赖与构建产物。
const SNAPSHOT_SKIP: [&str; 11] = [
    ".git",
    META_DIR,
    "node_modules",
    "dist",
    "target",
    ".venv",
    "venv",
    "__pycache__",
    ".next",
    "build",
    ".idea",
];

/// 快照文件数上限；超过就不做快照，避免扫描超大仓库。
#[allow(dead_code)]
const SNAPSHOT_LIMIT: usize = 20_000;

/// 项目目录里每个文件的大小与修改时间，用来判断一次任务到底改了哪些文件。
#[allow(dead_code)]
pub type TreeSnapshot = HashMap<String, (u64, u128)>;

/// Windows 上 `git.exe` 是控制台程序，不设 `CREATE_NO_WINDOW` 每次调用都会闪黑窗。
fn git_command() -> Command {
    #[allow(unused_mut)]
    let mut command = Command::new("git");
    #[cfg(windows)]
    {
        use std::os::windows::process::CommandExt;
        const CREATE_NO_WINDOW: u32 = 0x0800_0000;
        command.creation_flags(CREATE_NO_WINDOW);
    }
    command
}

/// 仓库级 git 调用：带上 `-c safe.directory=<项目目录>`。
/// 项目目录属主与当前用户不同（跨盘、他人目录很常见）时，git 会以
/// dubious ownership 拒绝一切子命令；只对仓库根声明信任，不动用户全局配置。
fn repo_git(repo: &Path) -> Command {
    let mut command = git_command();
    command.arg("-c").arg(format!(
        "safe.directory={}",
        repo.display().to_string().replace('\\', "/")
    ));
    command
}

/// 提取 git 子进程的 stderr，压成一行。git 的真实失败原因（dubious ownership、
/// 路径不存在等）都在 stderr 里，不透传的话接口只剩一句「git add 失败」让人猜。
fn git_stderr(stderr: &[u8]) -> String {
    let text = String::from_utf8_lossy(stderr).trim().to_string();
    if text.is_empty() {
        return "（git 没有输出错误原因）".to_string();
    }
    crate::protocol::one_line(&text, 200)
}

/// 给目录拍一张快照（相对路径 → 大小 + 修改时间）。
#[allow(dead_code)]
pub fn snapshot_tree(root: &Path) -> Result<TreeSnapshot> {
    let mut map: TreeSnapshot = HashMap::new();
    let mut stack = vec![root.to_path_buf()];
    while let Some(dir) = stack.pop() {
        let Ok(entries) = std::fs::read_dir(&dir) else {
            continue;
        };
        for entry in entries.flatten() {
            let path = entry.path();
            let Ok(meta) = entry.metadata() else {
                continue;
            };
            if meta.is_dir() {
                let name = entry.file_name().to_string_lossy().to_string();
                if SNAPSHOT_SKIP.contains(&name.as_str()) {
                    continue;
                }
                stack.push(path);
            } else if meta.is_file() {
                if map.len() >= SNAPSHOT_LIMIT {
                    bail!("项目目录文件超过 {SNAPSHOT_LIMIT} 个，无法精确统计本次改动，已跳过提交");
                }
                let rel = path
                    .strip_prefix(root)
                    .unwrap_or(&path)
                    .to_string_lossy()
                    .replace('\\', "/");
                let mtime = meta
                    .modified()
                    .ok()
                    .and_then(|time| time.duration_since(UNIX_EPOCH).ok())
                    .map(|d| d.as_millis())
                    .unwrap_or(0);
                map.insert(rel, (meta.len(), mtime));
            }
        }
    }
    Ok(map)
}

/// 对比快照，返回本次新增 / 修改 / 删除的文件（绝对路径）。
#[allow(dead_code)]
pub fn changed_paths(root: &Path, baseline: &TreeSnapshot) -> Result<Vec<PathBuf>> {
    let after = snapshot_tree(root)?;
    let mut changed: Vec<PathBuf> = Vec::new();
    for (rel, signature) in &after {
        if baseline.get(rel) != Some(signature) {
            changed.push(root.join(rel));
        }
    }
    for rel in baseline.keys() {
        if !after.contains_key(rel) {
            changed.push(root.join(rel));
        }
    }
    changed.sort();
    Ok(changed)
}

/// 目标项目目录下存放调度器数据的隐藏目录。
pub const META_DIR: &str = ".ai-team";

/// 会话元数据目录的子目录；代码不在元数据目录里，而是用户打开的目标目录。
pub const DIRS: [&str; 4] = ["input", "docs", "report", "logs"];
/// 旧布局（代码写在 `code/`）仍然需要这个目录。
#[cfg_attr(not(test), allow(dead_code))]
pub const LEGACY_DIRS: [&str; 5] = ["input", "docs", "code", "report", "logs"];

/// 旧布局（会话和代码都在 `workspaceRoot/task-*` 下）在列表里的虚拟工作区 ID。
pub const LEGACY_WORKSPACE_ID: &str = "legacy";

/// 项目说明书文件名：放在项目根目录，供后续 AI 会话直接读取。
pub const AGENTS_FILE_NAME: &str = "AGENTS.md";

/// 说明书最小体量：低于这个字节数基本只剩标题。
const MIN_AGENTS_BYTES: u64 = 400;

/// 说明书必须覆盖的章节（标题里包含关键字即算命中）。
const REQUIRED_AGENTS_SECTIONS: [(&str, &str); 5] = [
    ("概览", "概览"),
    ("命令", "命令"),
    ("入口", "入口"),
    ("主要流程", "主要流程"),
    ("改代码注意", "改代码注意"),
];

/// 一个可供扫描的工作区：注册表里的真实项目目录，或旧布局根目录。
#[derive(Debug, Clone)]
pub struct WorkspaceScope {
    pub workspace_id: String,
    pub name: String,
    /// 工作目录（旧布局下是任务根目录）。
    pub path: PathBuf,
    /// 会话元数据目录（`<path>/.ai-team`，旧布局就是 `<path>`）。
    pub meta: PathBuf,
    pub legacy: bool,
}

impl WorkspaceScope {
    /// 分组标题用的名字。
    pub fn display(&self) -> String {
        if self.legacy {
            "旧会话".to_string()
        } else {
            self.name.clone()
        }
    }
}

/// 扫描范围：已登记的工作区 + 旧布局根目录（永远在最后）。
pub fn workspace_scopes(
    store: &crate::store::SettingsStore,
    legacy_root: &Path,
) -> Vec<WorkspaceScope> {
    let mut scopes = Vec::new();
    if let Ok(records) = store.list_workspaces() {
        for record in records {
            let path = PathBuf::from(&record.path);
            scopes.push(WorkspaceScope {
                workspace_id: record.id,
                name: record.name,
                meta: meta_base(&path),
                path,
                legacy: false,
            });
        }
    }
    // 旧布局根目录在配置里常写成相对路径（`../workspace`），展示前取绝对路径。
    let legacy_path =
        std::fs::canonicalize(legacy_root).unwrap_or_else(|_| legacy_root.to_path_buf());
    scopes.push(WorkspaceScope {
        workspace_id: LEGACY_WORKSPACE_ID.to_string(),
        name: "旧会话".to_string(),
        meta: legacy_path.clone(),
        path: legacy_path,
        legacy: true,
    });
    scopes
}

/// 按任务 ID 在所有工作区里找会话。任务 ID 带工作区序号，不会跨区重名。
///
/// 找到后回填 `workspace_id`：归属由扫描到的目录决定，
/// 工作区记录被移除又重新打开（拿到新 ID）时，旧会话也仍然归到当前工作区。
pub fn find_task(
    store: &crate::store::SettingsStore,
    legacy_root: &Path,
    task_id: &str,
) -> Option<TaskWorkspace> {
    for scope in workspace_scopes(store, legacy_root) {
        if let Ok(mut ws) = TaskWorkspace::open(&scope.meta, task_id) {
            ws.workspace_id = Some(scope.workspace_id.clone());
            return Some(ws);
        }
    }
    None
}

/// 最近更新的会话（CLI `show` 不带 ID 时使用）。优先可见会话，其次才是软删除的。
pub fn latest_task(
    store: &crate::store::SettingsStore,
    legacy_root: &Path,
) -> Result<TaskWorkspace> {
    let mut visible: Option<(String, TaskWorkspace)> = None;
    let mut any: Option<(String, TaskWorkspace)> = None;
    for scope in workspace_scopes(store, legacy_root) {
        for ws in TaskWorkspace::list(&scope.meta)? {
            let Ok(state) = TaskState::load(&ws.state_path()) else {
                continue;
            };
            let newer = |slot: &Option<(String, TaskWorkspace)>| {
                slot.as_ref()
                    .map(|(at, _)| state.updated_at.as_str() > at.as_str())
                    .unwrap_or(true)
            };
            if newer(&any) {
                any = Some((state.updated_at.clone(), ws.clone()));
            }
            if !state.hidden && newer(&visible) {
                visible = Some((state.updated_at.clone(), ws));
            }
        }
    }
    visible
        .or(any)
        .map(|(_, ws)| ws)
        .with_context(|| format!("还没有任何会话：{}", legacy_root.display()))
}

#[derive(Debug, Clone)]
pub struct TaskWorkspace {
    pub task_id: String,
    /// 会话元数据目录（docs/report/logs/state.json 都在这里）。
    pub root: PathBuf,
    /// 代码所在的目标目录；`None` 表示旧布局，代码在 `root/code`。
    pub work_dir: Option<PathBuf>,
    /// 所属工作区 ID（新建会话时写入，读取时从 state.json 取）。
    pub workspace_id: Option<String>,
}

/// 目录形状：新布局（`<work>/.ai-team/task-*`）还是旧布局（`<root>/task-*`）。
fn layout_work_dir(meta_base: &Path) -> Option<PathBuf> {
    let is_meta = meta_base
        .file_name()
        .map(|name| name.to_string_lossy() == META_DIR)
        .unwrap_or(false);
    if is_meta {
        meta_base.parent().map(Path::to_path_buf)
    } else {
        None
    }
}

/// 解析用户输入的目录：必须是已存在的目录，返回规范化后的绝对路径。
pub fn canonical_dir(raw: &str) -> Result<PathBuf> {
    let text = raw.trim();
    if text.is_empty() {
        bail!("目录路径不能为空");
    }
    let path = Path::new(text);
    if !path.is_absolute() {
        bail!("请填写绝对路径：{text}");
    }
    let canonical =
        std::fs::canonicalize(path).with_context(|| format!("目录不存在或无法访问：{text}"))?;
    if !canonical.is_dir() {
        bail!("不是目录：{text}");
    }
    Ok(canonical)
}

/// 展示用路径：去掉 `canonicalize` 在 Windows 上加的 `\\?\` 前缀，并统一成正斜杠。
///
/// 提示词、状态台账和接口里都用这种形式：路径直接写进给模型的文本，
/// 统一分隔符可以避免 `D:\x\docs\REQ-001/REQUIREMENT.md` 这种混写。
/// Windows API 与各语言运行时都接受正斜杠，PathBuf::from 也能正常解析。
pub fn display_path(path: &Path) -> String {
    let text = path.display().to_string();
    let stripped = if let Some(rest) = text.strip_prefix(r"\\?\UNC\") {
        format!(r"\\{rest}")
    } else if let Some(rest) = text.strip_prefix(r"\\?\") {
        rest.to_string()
    } else {
        text
    };
    stripped.replace('\\', "/")
}

/// 目标目录下的元数据根：`<work>/.ai-team`。
pub fn meta_base(work_dir: &Path) -> PathBuf {
    work_dir.join(META_DIR)
}

/// 旧布局里最新的迭代子目录名（按名字排序取最后一个，`REQ-010` > `REQ-002`）。
fn latest_subdir(dir: &Path) -> Option<String> {
    let mut names: Vec<String> = std::fs::read_dir(dir)
        .ok()?
        .flatten()
        .filter(|entry| entry.path().is_dir())
        .filter_map(|entry| entry.file_name().to_str().map(str::to_string))
        .collect();
    names.sort();
    names.pop()
}

/// 在元数据根下原子占位一个会话目录；同一秒重复时追加 `-2`、`-3`。
fn create_task_dir(base: &Path, prefix: &str) -> Result<(String, PathBuf)> {
    let mut seq = 1u32;
    loop {
        let task_id = if seq == 1 {
            prefix.to_string()
        } else {
            format!("{prefix}-{seq}")
        };
        let root = base.join(&task_id);
        match std::fs::create_dir(&root) {
            Ok(()) => return Ok((task_id, root)),
            Err(err) if err.kind() == std::io::ErrorKind::AlreadyExists => {
                seq += 1;
                if seq > 999 {
                    bail!("同一秒内创建的任务过多，请稍后再试");
                }
            }
            Err(err) => bail!("创建任务目录失败：{}（{err}）", root.display()),
        }
    }
}

/// 首次在某个项目目录下建会话时，让 `.ai-team/` 不被用户版本库跟踪。
fn ensure_meta_gitignore(meta: &Path) -> Result<()> {
    let path = meta.join(".gitignore");
    if path.is_file() {
        return Ok(());
    }
    std::fs::write(
        &path,
        "# ai-team 调度器的会话数据（文档/报告/日志），不进入用户版本库\n*\n!.gitignore\n",
    )
    .with_context(|| format!("写入 {} 失败", path.display()))?;
    Ok(())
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

/// 一条测试用例的解析结果：编号 + 它声明的对应项。
///
/// `mapped` 表示用例正文里写了「对应：…」这一行（内容不限）。没有
/// `ACCEPTANCE.md` 的任务拿不到 `AC-n` 编号，PM 会写「任务书验收 1」
/// 之类的引用，硬要求 `AC-n` 会让这类任务的用例永远不合格。
#[derive(Debug, Clone)]
pub struct TestCaseItem {
    pub id: String,
    pub acs: Vec<String>,
    pub mapped: bool,
}

#[derive(Debug, Clone, Default)]
pub struct TestsValidation {
    pub exists: bool,
    pub ok: bool,
    pub tc_count: usize,
    pub problems: Vec<String>,
}

impl TestsValidation {
    pub fn describe(&self) -> String {
        if self.problems.is_empty() {
            format!("测试用例齐备，共 {} 条", self.tc_count)
        } else {
            format!("测试用例不合格：{}", self.problems.join("；"))
        }
    }
}

/// 检查报告的「测试用例执行」表是否覆盖了 TESTS.md 的每一条 TC。
#[derive(Debug, Clone, Default)]
pub struct ReviewTestsCheck {
    /// TESTS.md 存在时才要求报告里有执行表。
    pub required: bool,
    pub has_table: bool,
    pub ok: bool,
    pub missing_tcs: Vec<String>,
}

impl ReviewTestsCheck {
    pub fn describe(&self) -> String {
        let mut parts = Vec::new();
        if !self.has_table {
            parts.push("缺少「## 测试用例执行」一节".to_string());
        }
        if !self.missing_tcs.is_empty() {
            parts.push(format!("漏判定：{}", self.missing_tcs.join("、")));
        }
        parts.join("；")
    }
}

/// DESIGN.md 必须包含的 8 个章节标题，与 `pm_prototype.md` 提示词一字不差。
pub const DESIGN_SECTIONS: [&str; 8] = [
    "## 1. 页面清单",
    "## 2. 设计令牌",
    "## 3. 组件清单",
    "## 4. 页面结构与布局",
    "## 5. 交互与状态矩阵",
    "## 6. 文案清单",
    "## 7. 素材与图标",
    "## 8. 假设、不做范围与变更记录",
];

/// 页面顶部机读注释行的前缀（`<!-- @page home | F-1 | AC-1 -->`）。
const PROTOTYPE_PAGE_TAG: &str = "<!-- @page ";

/// DESIGN.md 的最小字节数。
const MIN_DESIGN_BYTES: u64 = 400;

/// 原型交接包的校验结果：页面 HTML、设计令牌、八节交接说明、机读追溯行。
#[derive(Debug, Clone, Default)]
pub struct PrototypeValidation {
    pub missing_html: bool,
    pub missing_tokens: bool,
    pub missing_design: bool,
    pub design_too_short: bool,
    pub missing_sections: Vec<String>,
    pub pages_without_tag: Vec<String>,
    pub ok: bool,
}

impl PrototypeValidation {
    /// 给 PM 重试时的具体原因，避免它只看到「不合格」。
    pub fn describe(&self) -> String {
        if self.ok {
            return "原型交接包齐备（页面 HTML、tokens.css、DESIGN.md 八节、@page 机读行）"
                .to_string();
        }
        let mut parts = Vec::new();
        if self.missing_html {
            parts.push("没有任何可预览的 HTML 页面".to_string());
        }
        if self.missing_tokens {
            parts.push("缺失：tokens.css".to_string());
        }
        if self.missing_design {
            parts.push("缺失：DESIGN.md".to_string());
        } else if self.design_too_short {
            parts.push("DESIGN.md 内容过短（少于 400 字节）".to_string());
        }
        if !self.missing_sections.is_empty() {
            parts.push(format!(
                "DESIGN.md 缺少章节：{}",
                self.missing_sections.join("、")
            ));
        }
        if !self.pages_without_tag.is_empty() {
            parts.push(format!(
                "缺少 @page 机读行：{}",
                self.pages_without_tag.join("、")
            ));
        }
        parts.join("；")
    }
}

/// 项目说明书的校验结果：文件存在、体量达标、必需章节齐全。
#[derive(Debug, Clone, Default)]
pub struct AgentsValidation {
    pub path: String,
    pub exists: bool,
    pub bytes: u64,
    pub sections: usize,
    pub missing_sections: Vec<String>,
    pub ok: bool,
}

impl AgentsValidation {
    /// 给 PM 重试时的具体原因，避免它只看到「不合格」。
    pub fn describe(&self) -> String {
        if self.ok {
            return format!(
                "项目说明书已就绪：{}（{} 字节，{} 个章节）",
                self.path, self.bytes, self.sections
            );
        }
        if !self.exists {
            return format!("文件不存在：{}", self.path);
        }
        let mut parts = Vec::new();
        if self.bytes < MIN_AGENTS_BYTES {
            parts.push(format!(
                "内容过短（{} 字节，至少 {} 字节）",
                self.bytes, MIN_AGENTS_BYTES
            ));
        }
        if !self.missing_sections.is_empty() {
            parts.push(format!("缺少章节：{}", self.missing_sections.join("、")));
        }
        if parts.is_empty() {
            format!("{} 未通过校验", self.path)
        } else {
            format!("{}：{}", self.path, parts.join("；"))
        }
    }
}

impl TaskWorkspace {
    /// 在用户打开的项目目录下新建会话：元数据落 `<work>/.ai-team/task-*`，
    /// 代码直接写在该项目目录里。
    ///
    /// `workspace_seq` 是工作区序号，会话 ID 带上它可以保证不同工作区里
    /// 同一秒创建的会话也不会重名（API 只用任务 ID 定位会话）。
    pub fn create_in(
        work_dir: &Path,
        workspace_seq: u32,
        workspace_id: Option<&str>,
        title_hint: Option<&str>,
    ) -> Result<Self> {
        std::fs::create_dir_all(work_dir)
            .with_context(|| format!("无法创建/访问工作目录：{}", work_dir.display()))?;
        let meta = meta_base(work_dir);
        std::fs::create_dir_all(&meta).with_context(|| format!("创建 {} 失败", meta.display()))?;
        ensure_meta_gitignore(&meta)?;

        let stamp = Local::now().format("%Y%m%d-%H%M%S").to_string();
        // 用 create_dir 的原子性占位，避免并发请求挑到同一个目录、互相覆盖 state.json。
        let (task_id, root) = create_task_dir(&meta, &format!("task-{workspace_seq}-{stamp}"))?;
        Self::init_layout(&root, &DIRS)?;

        let ws = Self {
            task_id,
            root,
            work_dir: Some(work_dir.to_path_buf()),
            workspace_id: workspace_id.map(str::to_string),
        };
        if let Some(title) = title_hint {
            std::fs::write(ws.root.join("logs/task.txt"), format!("{title}\n"))?;
        }
        Ok(ws)
    }

    /// 旧布局：任务目录与代码都放在指定根目录下（`<base>/task-*/code`）。
    /// 保留给历史数据和测试，网页新建会话一律走 [`Self::create_in`]。
    #[cfg_attr(not(test), allow(dead_code))]
    pub fn create(base: &Path, title_hint: Option<&str>) -> Result<Self> {
        std::fs::create_dir_all(base)
            .with_context(|| format!("创建工作区根目录失败：{}", base.display()))?;

        let stamp = Local::now().format("%Y%m%d-%H%M%S").to_string();
        let (task_id, root) = create_task_dir(base, &format!("task-{stamp}"))?;
        Self::init_layout(&root, &LEGACY_DIRS)?;

        let ws = Self {
            task_id,
            root,
            work_dir: None,
            workspace_id: None,
        };
        if let Some(title) = title_hint {
            std::fs::write(ws.root.join("logs/task.txt"), format!("{title}\n"))?;
        }
        Ok(ws)
    }

    fn init_layout(root: &Path, dirs: &[&str]) -> Result<()> {
        for dir in dirs {
            std::fs::create_dir_all(root.join(dir))
                .with_context(|| format!("创建任务子目录失败：{}", root.join(dir).display()))?;
        }
        Ok(())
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
            work_dir: layout_work_dir(base),
            workspace_id: None,
        })
    }

    /// 列出元数据根目录下所有会话（按 state.json 修改时间倒序）。
    pub fn list(base: &Path) -> Result<Vec<Self>> {
        if !base.is_dir() {
            return Ok(Vec::new());
        }
        let work_dir = layout_work_dir(base);
        let mut tasks = Vec::new();
        for entry in std::fs::read_dir(base)
            .with_context(|| format!("读取工作区失败：{}", base.display()))?
        {
            let entry = entry?;
            if !entry.file_type()?.is_dir() {
                continue;
            }
            let name = entry.file_name().to_string_lossy().to_string();
            // 目标目录可能同时被别的工作区登记，元数据里只认 task-*。
            if !name.starts_with("task-") {
                continue;
            }
            let root = entry.path();
            if !root.join("state.json").is_file() {
                continue;
            }
            tasks.push(Self {
                task_id: name,
                root,
                work_dir: work_dir.clone(),
                workspace_id: None,
            });
        }
        tasks.sort_by(|a, b| {
            let ta = a.state_path().metadata().and_then(|m| m.modified()).ok();
            let tb = b.state_path().metadata().and_then(|m| m.modified()).ok();
            tb.cmp(&ta)
        });
        Ok(tasks)
    }

    pub fn state_path(&self) -> PathBuf {
        self.root.join("state.json")
    }

    pub fn input_path(&self) -> PathBuf {
        self.root.join("input/REQUIREMENT.md")
    }

    /// 文档目录。新会话就是 `docs/`；旧会话如果只有
    /// `docs/iterations/REQ-00x/`，自动读最新那个，零搬迁。
    pub fn docs_dir(&self) -> PathBuf {
        self.root.join(self.docs_relative())
    }

    /// 工作区元数据目录（新布局 `<work>/.ai-team`，旧布局就是工作区根）。
    ///
    /// 技能副本、`control.token` 这类「工作区级共享」的东西放在这里，
    /// 不能放进会话目录 `root`——会话是按任务分的，技能副本全工作区共用一份。
    pub fn meta_base(&self) -> PathBuf {
        self.root
            .parent()
            .map(Path::to_path_buf)
            .unwrap_or_else(|| self.root.clone())
    }

    pub fn docs_relative(&self) -> String {
        if self.root.join("docs/REQUIREMENT.md").is_file() {
            return "docs".to_string();
        }
        if let Some(name) = latest_subdir(&self.root.join("docs/iterations")) {
            return format!("docs/iterations/{name}");
        }
        "docs".to_string()
    }

    /// 审查/交付报告目录。新会话是 `report/`；旧会话沿用最新的
    /// `report/iterations/REQ-00x/`。
    pub fn report_relative(&self) -> String {
        if let Some(name) = latest_subdir(&self.root.join("report/iterations")) {
            return format!("report/iterations/{name}");
        }
        "report".to_string()
    }

    pub fn report_dir(&self) -> PathBuf {
        self.root.join(self.report_relative())
    }

    pub fn ensure_report_dir(&self) -> Result<PathBuf> {
        let dir = self.report_dir();
        std::fs::create_dir_all(&dir)
            .with_context(|| format!("创建报告目录失败：{}", dir.display()))?;
        Ok(dir)
    }

    /// 开新一轮大任务前，把当前三份文档快照到 `docs/archive/<时间戳>/`。
    /// 返回归档目录；没有文档时返回 None。
    pub fn archive_docs(&self) -> Result<Option<PathBuf>> {
        let dir = self.docs_dir();
        if !dir.is_dir() {
            return Ok(None);
        }
        let stamp = Local::now().format("%Y%m%d-%H%M%S").to_string();
        let target = self.root.join("docs/archive").join(stamp);
        let mut copied = false;
        for name in ["REQUIREMENT.md", "ACCEPTANCE.md", "HANDOFF.md"] {
            let source = dir.join(name);
            if !source.is_file() {
                continue;
            }
            std::fs::create_dir_all(&target)
                .with_context(|| format!("创建文档归档目录失败：{}", target.display()))?;
            std::fs::copy(&source, target.join(name))
                .with_context(|| format!("归档文档失败：{}", source.display()))?;
            copied = true;
        }
        Ok(copied.then_some(target))
    }

    /// 派工单目录：PM 每次派活都写一份任务书，开发只认它。
    pub fn assign_dir(&self) -> PathBuf {
        self.root.join("assign")
    }

    /// 本次派工单的固定入口。开发提示词里只写这一个路径，
    /// 内容每次由 PM 重写；旧的一份在写入前归档。
    pub fn assign_path(&self) -> PathBuf {
        self.assign_dir().join("ASSIGN.md")
    }

    pub fn assign_display(&self) -> String {
        display_path(&self.assign_path())
    }

    /// 这个会话已经派过几次活（`assign/` 下 ASSIGN*.md 的份数）。
    /// 用于给每次开发的日志文件编号，避免第二轮把第一轮的提示词/事件流覆盖掉。
    pub fn assign_round(&self) -> u32 {
        let Ok(entries) = std::fs::read_dir(self.assign_dir()) else {
            return 0;
        };
        entries
            .flatten()
            .filter(|entry| {
                let name = entry.file_name().to_string_lossy().to_string();
                name.starts_with("ASSIGN") && name.ends_with(".md")
            })
            .count() as u32
    }

    /// 把上一份派工单改名成 `assign/ASSIGN-001.md`（序号递增）。
    /// 返回归档后的路径；没有旧派工单时返回 None。
    pub fn archive_assign(&self) -> Result<Option<PathBuf>> {
        let current = self.assign_path();
        if !current.is_file() {
            return Ok(None);
        }
        let dir = self.assign_dir();
        let mut seq = 1u32;
        let target = loop {
            let candidate = dir.join(format!("ASSIGN-{seq:03}.md"));
            if !candidate.exists() {
                break candidate;
            }
            if seq >= 999 {
                bail!("派工单归档数量已达上限（999 份）");
            }
            seq += 1;
        };
        std::fs::rename(&current, &target)
            .with_context(|| format!("归档派工单失败：{}", current.display()))?;
        Ok(Some(target))
    }

    /// 写入本次派工单：机器头 + PM 的任务书正文（可选派发理由）。
    /// 调用方负责先调 `archive_assign` 归档上一份。
    pub fn write_assign(
        &self,
        task_id: &str,
        title: &str,
        brief: &str,
        reason: &str,
    ) -> Result<PathBuf> {
        let dir = self.assign_dir();
        std::fs::create_dir_all(&dir)
            .with_context(|| format!("创建派工单目录失败：{}", dir.display()))?;
        let path = self.assign_path();
        let mut content = format!(
            "# 本次任务书\n\n- 会话：{task_id} · {title}\n- 派发人：PM\n- 派发时间：{}\n\n---\n\n{}\n",
            Local::now().format("%Y-%m-%d %H:%M:%S"),
            brief.trim()
        );
        let reason = reason.trim();
        if !reason.is_empty() {
            content.push_str(&format!("\n---\n\n## 派发理由（PM 自述）\n\n{reason}\n"));
        }
        std::fs::write(&path, content)
            .with_context(|| format!("写入派工单失败：{}", path.display()))?;
        Ok(path)
    }

    /// PM 调用控制接口时携带的令牌文件。
    pub fn control_token_path(&self) -> PathBuf {
        self.root.join("control.token")
    }

    #[allow(dead_code)]
    pub fn control_token(&self) -> String {
        std::fs::read_to_string(self.control_token_path())
            .map(|text| text.trim().to_string())
            .unwrap_or_default()
    }

    /// 读取或生成会话控制令牌（每个会话一份，PM 从这里拿）。
    pub fn ensure_control_token(&self) -> Result<String> {
        self.ensure_named_token(self.control_token_path(), "pm")
    }

    /// 开发角色专用的信号令牌文件（只能调 `/signal`，拿不到 PM 的控制接口）。
    pub fn dev_control_token_path(&self) -> PathBuf {
        self.root.join("control-dev.token")
    }

    /// 测试角色专用的信号令牌文件。
    pub fn test_control_token_path(&self) -> PathBuf {
        self.root.join("control-test.token")
    }

    #[allow(dead_code)]
    pub fn dev_control_token(&self) -> String {
        std::fs::read_to_string(self.dev_control_token_path())
            .map(|text| text.trim().to_string())
            .unwrap_or_default()
    }

    #[allow(dead_code)]
    pub fn test_control_token(&self) -> String {
        std::fs::read_to_string(self.test_control_token_path())
            .map(|text| text.trim().to_string())
            .unwrap_or_default()
    }

    pub fn ensure_dev_control_token(&self) -> Result<String> {
        self.ensure_named_token(self.dev_control_token_path(), "dev")
    }

    pub fn ensure_test_control_token(&self) -> Result<String> {
        self.ensure_named_token(self.test_control_token_path(), "test")
    }

    fn ensure_named_token(&self, path: PathBuf, label: &str) -> Result<String> {
        if let Ok(existing) = std::fs::read_to_string(&path) {
            let existing = existing.trim().to_string();
            if existing.len() >= 16 {
                return Ok(existing);
            }
        }
        use std::hash::{Hash, Hasher};
        let seed = format!(
            "{}:{}:{}:{}",
            self.task_id,
            label,
            std::process::id(),
            Local::now().timestamp_nanos_opt().unwrap_or_default()
        );
        let mut hasher = std::collections::hash_map::DefaultHasher::new();
        seed.hash(&mut hasher);
        let first = hasher.finish();
        seed.chars().rev().collect::<String>().hash(&mut hasher);
        let second = hasher.finish();
        let token = format!("{first:016x}{second:016x}");
        std::fs::write(&path, &token).with_context(|| format!("写入 {} 失败", path.display()))?;
        Ok(token)
    }

    /// 读取最近的框架事件时间线（阶段标题、调度器信息/警告/错误），给“开发中在线问答”
    /// 提供当前进度。
    ///
    /// 角色动作（旧时间线里的 `[pm]`/`[dev]`/`[test]` 行）与多行详情续行一律跳过：
    /// 角色过程只以 ACP transcript 为准，且续行里可能含有以 `- ` 开头的中文/英文
    /// 列表项，不能原样塞进给 PM 的 recent 上下文。
    pub fn recent_timeline(&self, max_lines: usize) -> String {
        let path = self.logs_dir().join("timeline.md");
        let Ok(text) = std::fs::read_to_string(path) else {
            return "暂无进度记录。".to_string();
        };
        let lines: Vec<&str> = text
            .lines()
            .filter(|line| {
                crate::timeline::parse_line(line, &self.task_id)
                    .is_some_and(|event| event.is_framework_event())
            })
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

    /// 原型图目录：新布局直接写在用户项目里 `docs/prototype/`，浏览器能直接打开、
    /// 资源管理器里也找得到；旧布局（代码在会话目录）仍放 `{{TASK_DIR}}/prototype/`。
    pub fn prototype_dir(&self) -> PathBuf {
        match &self.work_dir {
            Some(dir) => dir.join("docs").join("prototype"),
            None => self.root.join("prototype"),
        }
    }

    /// 旧版原型目录：新布局上线前的会话产物在 `.ai-team/task-*/prototype/`，只读兼容。
    pub fn legacy_prototype_dir(&self) -> PathBuf {
        self.root.join("prototype")
    }

    /// 实际生效的原型目录：新位置优先，没有产物时回退旧位置。
    pub fn prototype_root(&self) -> PathBuf {
        if dir_has_html(&self.prototype_dir()) {
            self.prototype_dir()
        } else if dir_has_html(&self.legacy_prototype_dir()) {
            self.legacy_prototype_dir()
        } else {
            self.prototype_dir()
        }
    }

    pub fn prototype_display(&self) -> String {
        display_path(&self.prototype_dir())
    }

    /// 本轮原型独占的目录：`docs/prototype/<yyyyMMdd>-<功能名>`。
    ///
    /// 每次产出都新建一个目录（同日同名追加 `-2`、`-3`…），历史原型原样保留，
    /// 不会被下一轮覆盖；同一功能改多轮也能逐版本对照。
    pub fn new_prototype_dir(&self, feature: &str) -> PathBuf {
        let base = self.prototype_dir();
        let date = Local::now().format("%Y%m%d").to_string();
        let slug = feature_slug(feature);
        let mut seq = 1;
        loop {
            let name = if seq == 1 {
                format!("{date}-{slug}")
            } else {
                format!("{date}-{slug}-{seq}")
            };
            let dir = base.join(name);
            if !dir.exists() {
                return dir;
            }
            seq += 1;
        }
    }

    /// 指定目录的原型入口文件（相对该目录），优先 `index.html`。
    pub fn prototype_entry_in(&self, dir: &Path) -> Option<String> {
        let entries = std::fs::read_dir(dir).ok()?;
        let mut first: Option<String> = None;
        for entry in entries.flatten() {
            let path = entry.path();
            if !is_html_file(&path) || !file_is_non_empty(&path, 50) {
                continue;
            }
            let name = path.file_name()?.to_string_lossy().to_string();
            if name.eq_ignore_ascii_case("index.html") {
                return Some(name);
            }
            first.get_or_insert(name);
        }
        first
    }

    /// 校验原型交接包：页面 HTML + `tokens.css` + `DESIGN.md`（8 个固定章节）
    /// + 每个页面的 `@page` 机读行。
    /// 旧布局回落时（新目录没有 html 但旧目录有）维持旧行为，不强制旧会话补包。
    pub fn validate_prototype_pack(&self) -> PrototypeValidation {
        let dir = self.prototype_dir();
        if self.work_dir.is_some()
            && !dir_has_html(&dir)
            && dir_has_html(&self.legacy_prototype_dir())
        {
            return PrototypeValidation {
                ok: true,
                ..Default::default()
            };
        }
        self.validate_prototype_pack_in(&dir)
    }

    /// 校验指定目录的交接包（每轮原型独占一个功能目录，校验只看这一轮）。
    pub fn validate_prototype_pack_in(&self, dir: &Path) -> PrototypeValidation {
        let mut report = PrototypeValidation::default();
        report.missing_html = !dir_has_html(dir);
        report.missing_tokens = !file_is_non_empty(&dir.join("tokens.css"), 1);
        let design = dir.join("DESIGN.md");
        if design.is_file() {
            match std::fs::read_to_string(&design) {
                Ok(content) => {
                    if (content.len() as u64) < MIN_DESIGN_BYTES {
                        report.design_too_short = true;
                    }
                    for section in DESIGN_SECTIONS {
                        if !content.contains(section) {
                            report.missing_sections.push((*section).to_string());
                        }
                    }
                }
                Err(_) => report.missing_design = true,
            }
        } else {
            report.missing_design = true;
        }
        if let Ok(entries) = std::fs::read_dir(dir) {
            for entry in entries.flatten() {
                let path = entry.path();
                if !is_html_file(&path) || !file_is_non_empty(&path, 50) {
                    continue;
                }
                let Some(name) = path.file_name().map(|n| n.to_string_lossy().to_string()) else {
                    continue;
                };
                if name.eq_ignore_ascii_case("index.html") {
                    continue;
                }
                let has_tag = std::fs::read_to_string(&path)
                    .map(|content| content.contains(PROTOTYPE_PAGE_TAG))
                    .unwrap_or(false);
                if !has_tag {
                    report.pages_without_tag.push(name);
                }
            }
        }
        report.ok = !report.missing_html
            && !report.missing_tokens
            && !report.missing_design
            && !report.design_too_short
            && report.missing_sections.is_empty()
            && report.pages_without_tag.is_empty();
        report
    }

    /// 原型页面列表，供聊天里的「文件名按钮」使用：
    /// 新布局返回项目内的**绝对路径**（`code:` 前缀），地址里因此带完整项目路径；
    /// 旧布局返回相对会话目录的路径。
    /// 指定目录的原型文件列表（本轮产出，供聊天按钮与预览使用）。
    pub fn prototype_files_in(&self, dir: &Path) -> Vec<String> {
        let code_dir = self.code_dir();
        let new_layout = self.work_dir.is_some() && dir.starts_with(&code_dir);
        let base = if new_layout {
            code_dir
        } else {
            self.root.clone()
        };
        let Ok(entries) = std::fs::read_dir(&dir) else {
            return Vec::new();
        };
        let mut files: Vec<String> = entries
            .flatten()
            .filter(|entry| {
                let path = entry.path();
                path.is_file() && is_html_file(&path) && file_is_non_empty(&path, 50)
            })
            .filter_map(|entry| {
                let path = entry.path();
                if new_layout {
                    return Some(format!("code:{}", display_path(&path)));
                }
                path.strip_prefix(&base)
                    .ok()
                    .map(|rel| rel.to_string_lossy().replace('\\', "/"))
            })
            .collect();
        files.sort_by(|a, b| {
            let a_index = a.ends_with("index.html");
            let b_index = b.ends_with("index.html");
            b_index.cmp(&a_index).then(a.cmp(b))
        });
        // 交接规格文件排在页面之后（存在才加）：入口 html → 其余页面 → DESIGN.md → tokens.css。
        for name in ["DESIGN.md", "tokens.css"] {
            let path = dir.join(name);
            if !file_is_non_empty(&path, 1) {
                continue;
            }
            if new_layout {
                files.push(format!("code:{}", display_path(&path)));
            } else if let Ok(rel) = path.strip_prefix(&base) {
                files.push(rel.to_string_lossy().replace('\\', "/"));
            }
        }
        files
    }

    /// 代码目录：新布局就是用户打开的项目目录，旧布局是 `root/code`。
    pub fn code_dir(&self) -> PathBuf {
        match &self.work_dir {
            Some(dir) => dir.clone(),
            None => self.root.join("code"),
        }
    }

    /// 代码目录的展示路径（去掉 Windows 的 `\\?\` 前缀）。
    pub fn code_display(&self) -> String {
        display_path(&self.code_dir())
    }

    /// 项目说明书：项目根目录下的 `AGENTS.md`（给 AI 的上下文文件）。
    pub fn agents_md_path(&self) -> PathBuf {
        self.code_dir().join(AGENTS_FILE_NAME)
    }

    pub fn agents_md_display(&self) -> String {
        display_path(&self.agents_md_path())
    }

    /// 校验项目说明书：只看文件证据，不看 PM 自述。
    pub fn validate_agents_md(&self) -> AgentsValidation {
        let path = self.agents_md_path();
        let mut report = AgentsValidation {
            path: display_path(&path),
            ..AgentsValidation::default()
        };
        let Ok(meta) = std::fs::metadata(&path) else {
            return report;
        };
        report.exists = meta.is_file();
        report.bytes = meta.len();
        if !report.exists {
            return report;
        }
        let text = std::fs::read_to_string(&path).unwrap_or_default();
        let headings: Vec<String> = text
            .lines()
            .filter_map(|line| line.trim().strip_prefix("## "))
            .map(|line| line.trim().to_string())
            .collect();
        report.sections = headings.len();
        for (key, hint) in REQUIRED_AGENTS_SECTIONS {
            if !headings.iter().any(|heading| heading.contains(key)) {
                report.missing_sections.push((*hint).to_string());
            }
        }
        report.ok = report.bytes >= MIN_AGENTS_BYTES && report.missing_sections.is_empty();
        report
    }

    /// 当前 REQ 文档目录的绝对路径，供提示词使用。
    pub fn docs_display(&self) -> String {
        display_path(&self.docs_dir())
    }

    /// 复杂任务的测试用例文件绝对路径，供提示词使用。
    ///
    /// 必须给绝对路径：PM 的 cwd 是会话目录，但模型经常按项目根拼相对路径，
    /// 实测会写成 `<项目>/docs/TESTS.md` 而检查阶段读的是会话目录。
    pub fn tests_display(&self) -> String {
        display_path(&self.docs_dir().join("TESTS.md"))
    }

    /// 当前 REQ 报告目录的绝对路径，供提示词使用。
    pub fn report_display(&self) -> String {
        display_path(&self.report_dir())
    }

    /// 检查报告的绝对路径，供提示词使用。
    pub fn review_display(&self, round: u32) -> String {
        display_path(&self.review_path(round))
    }

    /// 旧布局的单一开发报告。仅用于兼容旧会话与「还没有编号报告」的回退。
    pub fn dev_report(&self) -> PathBuf {
        self.root.join("report/REPORT.md")
    }

    /// 第 `round` 份开发报告的相对路径。
    pub fn dev_report_relative(&self, round: u32) -> String {
        format!("report/REPORT-{round}.md")
    }

    pub fn dev_report_path(&self, round: u32) -> PathBuf {
        self.root.join(self.dev_report_relative(round))
    }

    pub fn dev_report_display(&self, round: u32) -> String {
        display_path(&self.dev_report_path(round))
    }

    /// 下一个可用的开发报告编号：扫描 `report/` 下已有的 `REPORT-<n>.md`，取最大值 +1。
    pub fn next_dev_report_round(&self) -> u32 {
        let mut max = 0u32;
        if let Ok(entries) = std::fs::read_dir(self.root.join("report")) {
            for entry in entries.flatten() {
                let name = entry.file_name().to_string_lossy().to_string();
                let Some(number) = name
                    .strip_prefix("REPORT-")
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

    /// 最近一份开发报告：有编号报告取编号最大的，否则回退旧布局的单一文件。
    pub fn latest_dev_report(&self) -> PathBuf {
        let latest = self.next_dev_report_round().saturating_sub(1);
        if latest > 0 {
            return self.dev_report_path(latest);
        }
        self.dev_report()
    }

    /// 「如何运行」所在的开发报告：优先第一份（增量报告只有它能写全运行方式），
    /// 第一份不存在时回退最新一份。
    pub fn dev_report_with_run_guide(&self) -> PathBuf {
        let first = self.dev_report_path(1);
        if first.is_file() {
            return first;
        }
        self.latest_dev_report()
    }

    pub fn changelog_path(&self) -> PathBuf {
        self.root.join("docs/CHANGELOG.md")
    }

    /// 变更单目录：每次派发都留一份可追溯记录。
    #[allow(dead_code)]
    pub fn changes_dir(&self) -> PathBuf {
        self.root.join("changes")
    }

    #[allow(dead_code)]
    pub fn change_path(&self, id: &str) -> PathBuf {
        self.changes_dir().join(format!("{id}.md"))
    }

    /// 补丁开发报告单独归档，不覆盖原来的 REPORT.md。
    #[allow(dead_code)]
    pub fn change_report_path(&self, id: &str) -> PathBuf {
        self.root.join("report/changes").join(format!("{id}.md"))
    }

    /// 在**项目目录**里执行受控 git 提交：只提交本次任务真正改过的文件。
    ///
    /// - 项目目录不是 git 仓库时直接报错，不会自动 `git init` 污染用户仓库；
    /// - 只 `git add` 传入的路径，不扫无关改动；
    /// - `message` 由调用方（PM）原样给出，框架不拼时间戳和会话标题；
    /// - 使用本次命令的临时身份，不修改用户的全局 git 配置；不 push、不 force；
    /// - 每条命令带 `-c safe.directory=<项目目录>`：目录属主与当前用户不同时
    ///   （dubious ownership）git 会拒绝一切操作，只对本次命令声明信任；
    /// - 失败时把 git 的 stderr 原因带进错误信息，PM 与用户不用猜。
    pub fn commit_paths(&self, message: &str, paths: &[PathBuf]) -> Result<String> {
        let repo = self.code_dir();
        if !repo.join(".git").exists() {
            bail!(
                "项目目录不是 git 仓库：{}。调度器不会自动创建仓库，请先在该目录 git init 或改到已有仓库的目录",
                display_path(&repo)
            );
        }
        let mut rels: Vec<String> = Vec::new();
        for path in paths {
            let Ok(rel) = path.strip_prefix(&repo) else {
                continue;
            };
            let rel = rel.to_string_lossy().replace('\\', "/");
            if rel.is_empty() || rel.starts_with(META_DIR) {
                continue;
            }
            rels.push(rel);
        }
        rels.sort();
        rels.dedup();
        if rels.is_empty() {
            bail!("本次没有可提交的项目文件改动");
        }

        let mut add = repo_git(&repo);
        add.arg("-C")
            .arg(&repo)
            .args(["add", "-A", "--"])
            .args(&rels);
        let out = add.output().with_context(|| "执行 git add 失败")?;
        if !out.status.success() {
            bail!("git add 失败：{}", git_stderr(&out.stderr));
        }

        let cached = repo_git(&repo)
            .arg("-C")
            .arg(&repo)
            .args(["diff", "--cached", "--quiet"])
            .output()
            .with_context(|| "检查 git 暂存区失败")?;
        match cached.status.code() {
            // --quiet 语义：0 = 暂存区为空；1 = 有改动，正常继续。
            Some(0) => bail!("没有可提交的改动"),
            Some(1) => {}
            _ => bail!("检查 git 暂存区失败：{}", git_stderr(&cached.stderr)),
        }

        let message = message.trim();
        if message.is_empty() {
            bail!("提交说明不能为空");
        }
        let out = repo_git(&repo)
            .args([
                "-c",
                "user.name=AI Team",
                "-c",
                "user.email=ai-team@local",
                "-C",
            ])
            .arg(&repo)
            .args(["commit", "-q", "-m", &message])
            .output()
            .with_context(|| "执行 git commit 失败")?;
        if !out.status.success() {
            bail!("git commit 失败：{}", git_stderr(&out.stderr));
        }

        let output = repo_git(&repo)
            .arg("-C")
            .arg(&repo)
            .args(["rev-parse", "--short", "HEAD"])
            .output()
            .with_context(|| "读取 commit hash 失败")?;
        if !output.status.success() {
            bail!("读取 commit hash 失败：{}", git_stderr(&output.stderr));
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

    /// 测试报告：`report/TEST-<n>.md`，与 PM 的检查报告分开存。
    pub fn test_relative(&self, round: u32) -> String {
        format!("{}/TEST-{round}.md", self.report_relative())
    }

    pub fn test_path(&self, round: u32) -> PathBuf {
        self.root.join(self.test_relative(round))
    }

    pub fn next_test_round(&self) -> u32 {
        let mut max = 0u32;
        if let Ok(entries) = std::fs::read_dir(self.report_dir()) {
            for entry in entries.flatten() {
                // 只认文件：同名目录（测试 harness / 异常残留）不能占用编号。
                if !entry.file_type().map(|t| t.is_file()).unwrap_or(false) {
                    continue;
                }
                let name = entry.file_name().to_string_lossy().to_string();
                let Some(number) = name
                    .strip_prefix("TEST-")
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

    pub fn delivery_path(&self) -> PathBuf {
        self.report_dir().join("DELIVERY.md")
    }

    pub fn logs_dir(&self) -> PathBuf {
        self.root.join("logs")
    }

    /// 最近一轮开发/修复日志的字节数。
    ///
    /// CLI 没上报 token 数时拿它当上下文大小的兜底指标：工具输出都进日志，
    /// 日志越大上下文通常越大。优先取当前 ACP 运行时的开发协议日志
    /// `logs/acp-dev.jsonl`；旧布局遗留的 `dev-*.jsonl` / `fix-*.jsonl` 作为兼容兜底。
    pub fn latest_dev_log_bytes(&self) -> u64 {
        let acp_log = self.logs_dir().join("acp-dev.jsonl");
        if let Ok(meta) = std::fs::metadata(&acp_log)
            && meta.len() > 0
        {
            return meta.len();
        }
        let Ok(entries) = std::fs::read_dir(self.logs_dir()) else {
            return 0;
        };
        entries
            .flatten()
            .filter_map(|entry| {
                let name = entry.file_name().to_string_lossy().to_string();
                let is_dev = (name.starts_with("dev-") || name.starts_with("fix-"))
                    && name.ends_with(".jsonl");
                if !is_dev {
                    return None;
                }
                let meta = entry.metadata().ok()?;
                Some((meta.modified().ok()?, meta.len()))
            })
            .max_by_key(|(modified, _)| *modified)
            .map(|(_, len)| len)
            .unwrap_or(0)
    }

    /// 项目级元数据目录：`<项目>/.ai-team`（旧布局退回会话根目录）。
    /// 跨会话共享的数据放这里——比如后台进程台账，"这个项目在跑什么"
    /// 是项目的事，不是哪个会话的事。
    pub fn project_meta_dir(&self) -> PathBuf {
        match &self.work_dir {
            Some(dir) => meta_base(dir),
            None => self.root.clone(),
        }
    }

    /// 项目级后台进程目录：`<项目>/.ai-team/runtime`。
    pub fn project_runtime_dir(&self) -> PathBuf {
        self.project_meta_dir().join("runtime")
    }

    pub fn timeline_path(&self) -> PathBuf {
        self.root.join("logs/timeline.md")
    }

    pub fn display_root(&self) -> String {
        display_path(&self.root)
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

    /// 项目内相对路径（正斜杠）：`docs/prototype/20261111-首页轮播图`。
    /// 不在项目目录内时原样返回绝对路径。
    pub fn project_relative(&self, path: &Path) -> String {
        let display = display_path(path);
        let base = self.code_display().replace('\\', "/");
        if base.is_empty() {
            return display;
        }
        // 用 get() 取前缀：路径里有非 ASCII 时按字节切片会切在字符中间。
        let head = display.get(..base.len()).unwrap_or("");
        let tail = display.get(base.len()..).unwrap_or("");
        if head.eq_ignore_ascii_case(&base) && tail.starts_with('/') {
            return tail.trim_start_matches('/').to_string();
        }
        display
    }

    pub fn chat_path(&self) -> PathBuf {
        self.root.join("chat.jsonl")
    }

    /// 聊天粘贴图片的落盘目录：`input/images/`。
    ///
    /// 放在任务目录（PM 的 cwd）而不是项目目录：既是会话产物，也不会污染用户仓库
    /// （`.ai-team/.gitignore` 已经是 `*`）。
    pub fn images_dir(&self) -> PathBuf {
        self.root.join("input/images")
    }

    /// 保存一张粘贴进来的图片，返回相对会话目录的路径（`input/images/xxx.png`）。
    ///
    /// 文件名完全由服务端生成，只按**文件魔数**决定扩展名：不信任前端给的
    /// Content-Type / 文件名，避免把任意内容伪装成图片写进会话目录。
    pub fn save_pasted_image(&self, bytes: &[u8]) -> Result<String> {
        if bytes.is_empty() {
            bail!("图片内容为空");
        }
        let (ext, _mime) = detect_image(bytes)
            .with_context(|| "只支持 PNG / JPEG / GIF / WebP 图片（无法识别文件头）")?;
        let dir = self.images_dir();
        std::fs::create_dir_all(&dir)
            .with_context(|| format!("创建图片目录失败：{}", dir.display()))?;
        let stamp = Local::now().format("%Y%m%d-%H%M%S").to_string();
        let mut seq = 1u32;
        let name = loop {
            let candidate = format!("paste-{stamp}-{seq:02}.{ext}");
            if !dir.join(&candidate).exists() {
                break candidate;
            }
            seq += 1;
        };
        let path = dir.join(&name);
        std::fs::write(&path, bytes)
            .with_context(|| format!("写入图片失败：{}", path.display()))?;
        Ok(format!("input/images/{name}"))
    }

    /// 读取会话目录里的可预览资源（图片 / 文本），给 `/tasks/{id}/file/raw` 用。
    pub fn read_task_asset(
        &self,
        relative: &str,
        max_bytes: u64,
    ) -> Result<(Vec<u8>, &'static str)> {
        read_asset_at(&self.resolve_inside(relative)?, max_bytes)
    }

    /// 从 `docs/ACCEPTANCE.md` 解析 AC 清单，供调试或后续界面使用。
    #[allow(dead_code)]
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

    /// 列出会话元数据里可预览的文件（docs / report / changes / logs / input / assign）。
    /// 项目源码不在元数据目录里，文件面板不展示大仓库内容。
    pub fn file_entries(&self) -> Vec<FileEntry> {
        let mut entries = Vec::new();
        for sub in [
            "input",
            "docs",
            "prototype",
            "report",
            "code",
            "changes",
            "logs",
            "assign",
        ] {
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

    /// 把任务内路径解析成绝对路径，并确保没有跳出任务目录。
    ///
    /// 既接受任务内的相对路径（文件列表、文件树），也接受任务内的绝对路径：
    /// `state.artifacts` 里存的是绝对路径（提示词要直接用），前端「硬证据」按钮
    /// 会把它原样传回来。绝对路径一样要落在任务目录内，越界与 `..` 一律拒绝。
    pub fn resolve_inside(&self, relative: &str) -> Result<PathBuf> {
        let root = std::fs::canonicalize(&self.root)
            .with_context(|| format!("任务目录不存在：{}", self.root.display()))?;
        let given = Path::new(relative);
        let target = if given.is_absolute() {
            std::fs::canonicalize(given).with_context(|| format!("文件不存在：{relative}"))?
        } else {
            if given
                .components()
                .any(|part| matches!(part, std::path::Component::ParentDir))
            {
                bail!("非法的文件路径：{relative}");
            }
            std::fs::canonicalize(root.join(given))
                .with_context(|| format!("文件不存在：{relative}"))?
        };
        if !target.starts_with(&root) {
            bail!("非法的文件路径：{relative}");
        }
        Ok(target)
    }

    /// 列出项目目录里的文件（「目录」页签用）：跳过依赖与构建产物，按路径排序。
    pub fn code_entries(&self, limit: usize) -> Vec<CodeFile> {
        let root = self.code_dir();
        let mut out: Vec<CodeFile> = Vec::new();
        let mut stack = vec![root.clone()];
        while let Some(dir) = stack.pop() {
            if out.len() >= limit {
                break;
            }
            let Ok(entries) = std::fs::read_dir(&dir) else {
                continue;
            };
            for entry in entries.flatten() {
                let name = entry.file_name().to_string_lossy().to_string();
                if SNAPSHOT_SKIP.contains(&name.as_str()) {
                    continue;
                }
                let path = entry.path();
                let Ok(file_type) = entry.file_type() else {
                    continue;
                };
                if file_type.is_dir() {
                    stack.push(path);
                } else if file_type.is_file() {
                    let Ok(rel) = path.strip_prefix(&root) else {
                        continue;
                    };
                    let rel_text = rel.to_string_lossy().replace('\\', "/");
                    if rel_text.starts_with(META_DIR) {
                        continue;
                    }
                    let size = entry.metadata().map(|meta| meta.len()).unwrap_or(0);
                    let image = image_mime(&path).is_some();
                    out.push(CodeFile {
                        path: rel_text,
                        size,
                        binary: !image && looks_binary_file(&path),
                        image,
                    });
                }
            }
        }
        out.sort_by(|a, b| a.path.cmp(&b.path));
        out.truncate(limit);
        out
    }

    /// 读取项目目录里的文本文件；二进制文件直接拒绝，不返回乱码。
    pub fn read_code_file(&self, relative: &str, max_bytes: usize) -> Result<(String, bool)> {
        let path = self.resolve_in_code(relative)?;
        if !path.is_file() {
            bail!("文件不存在：{relative}");
        }
        let bytes =
            std::fs::read(&path).with_context(|| format!("读取文件失败：{}", path.display()))?;
        if looks_binary(&bytes) {
            bail!("二进制文件不支持预览：{relative}");
        }
        let (slice, truncated) = if bytes.len() > max_bytes {
            (&bytes[..max_bytes], true)
        } else {
            (&bytes[..], false)
        };
        Ok((String::from_utf8_lossy(slice).to_string(), truncated))
    }

    /// 读取项目目录里的可预览资源（图片 / HTML / CSS / JS），返回（内容, MIME）。
    pub fn read_code_asset(
        &self,
        relative: &str,
        max_bytes: u64,
    ) -> Result<(Vec<u8>, &'static str)> {
        read_asset_at(&self.resolve_in_code(relative)?, max_bytes)
    }

    /// 把项目目录内的相对路径解析成绝对路径，并确保没有跳出项目目录。
    pub fn resolve_in_code(&self, relative: &str) -> Result<PathBuf> {
        resolve_under(&self.code_dir(), relative)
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

    /// 任务书里的「## 硬约束」小节原文；没有就返回 None。
    ///
    /// 这一段会被原文注入开发提示词（不靠开发自己去读任务书），
    /// 所以 PM 必须写成可执行的禁令，而不是背景说明。
    pub fn assign_hard_rules(&self) -> Option<String> {
        let text = std::fs::read_to_string(self.assign_path()).ok()?;
        let mut out = String::new();
        let mut in_section = false;
        for line in text.lines() {
            let trimmed = line.trim();
            if trimmed.starts_with("## ") {
                if in_section {
                    break;
                }
                if trimmed.trim_start_matches('#').trim().starts_with("硬约束") {
                    in_section = true;
                }
                continue;
            }
            if in_section {
                out.push_str(line);
                out.push('\n');
            }
        }
        let out = out.trim().to_string();
        (!out.is_empty()).then_some(out)
    }

    /// 复杂任务的测试用例文件（会话目录里，不是用户项目）。
    pub fn tests_path(&self) -> PathBuf {
        self.docs_dir().join("TESTS.md")
    }

    /// 解析 TESTS.md：从一条 `- TC-n：…` 到下一个 TC 之间的正文都算这条用例。
    pub fn parse_test_cases(&self) -> Vec<TestCaseItem> {
        let Ok(text) = std::fs::read_to_string(self.tests_path()) else {
            return Vec::new();
        };
        let mut items: Vec<TestCaseItem> = Vec::new();
        let mut block = String::new();
        for line in text.lines() {
            // 用例条目允许三种写法：`- TC-1：…`、`### TC-1：…`、`**TC-1**：…`。
            // 实测 PM 很爱写成三级标题，只认 bullet 会让一份正常的用例被判「没有任何用例」。
            let trimmed = line
                .trim()
                .trim_start_matches(['-', '*', '|', '#', ' ', '\t'])
                .trim();
            let upper = trimmed.to_ascii_uppercase();
            if upper.starts_with("TC-") {
                let number: String = upper[3..]
                    .chars()
                    .take_while(|c| c.is_ascii_digit())
                    .collect();
                if number.is_empty() {
                    continue;
                }
                if !items.is_empty() {
                    attach_case_acs(items.last_mut().expect("非空"), &block);
                }
                items.push(TestCaseItem {
                    id: format!("TC-{number}"),
                    acs: Vec::new(),
                    mapped: false,
                });
                block.clear();
                block.push_str(line);
                block.push('\n');
                continue;
            }
            if !items.is_empty() {
                block.push_str(line);
                block.push('\n');
            }
        }
        if !items.is_empty() {
            attach_case_acs(items.last_mut().expect("非空"), &block);
        }
        items
    }

    /// 校验 TESTS.md：存在才校验；不存在的任务（简单改动 / 老会话）视为通过。
    pub fn validate_tests(&self) -> TestsValidation {
        if !self.tests_path().is_file() {
            return TestsValidation {
                exists: false,
                ok: true,
                ..TestsValidation::default()
            };
        }
        let mut report = TestsValidation {
            exists: true,
            ..TestsValidation::default()
        };
        let bytes = std::fs::metadata(self.tests_path())
            .map(|m| m.len())
            .unwrap_or(0);
        if bytes < 80 {
            report.problems.push("文件太短（<80 字节）".to_string());
        }

        let cases = self.parse_test_cases();
        report.tc_count = cases.len();
        if cases.is_empty() {
            report
                .problems
                .push("没有任何 TC-n 用例（`- TC-1：` 或 `### TC-1：` 均可）".to_string());
        }

        let mut seen: Vec<String> = Vec::new();
        for case in &cases {
            if seen.iter().any(|id| id.eq_ignore_ascii_case(&case.id)) {
                report.problems.push(format!("{} 重复编号", case.id));
            }
            seen.push(case.id.clone());
            if !case.mapped {
                report.problems.push(format!(
                    "{} 没有写「对应：…」（有 ACCEPTANCE.md 时写 AC-n，没有时写任务书验收条目）",
                    case.id
                ));
            }
        }

        // 只有存在 ACCEPTANCE.md 时才做覆盖校验：任务书里的 AC 没有统一格式。
        if self.acceptance_doc().is_file() {
            let acceptance = parse_acceptance_items(&self.acceptance_doc());
            for item in acceptance {
                let covered = cases
                    .iter()
                    .any(|case| case.acs.iter().any(|ac| ac.eq_ignore_ascii_case(&item.id)));
                if !covered {
                    report
                        .problems
                        .push(format!("{} 没有被任何 TC 覆盖", item.id));
                }
            }
        }

        report.ok = report.problems.is_empty();
        report
    }

    /// 检查报告里的「测试用例执行」表是否覆盖了 TESTS.md 的每一条 TC。
    pub fn review_tests_check(&self, round: u32) -> ReviewTestsCheck {
        let required = self.tests_path().is_file();
        if !required {
            return ReviewTestsCheck {
                required: false,
                ok: true,
                ..ReviewTestsCheck::default()
            };
        }
        let content = std::fs::read_to_string(self.review_path(round)).unwrap_or_default();
        let has_table = content.contains("## 测试用例执行");
        let missing_tcs = self
            .parse_test_cases()
            .into_iter()
            .filter(|case| {
                !content
                    .to_ascii_uppercase()
                    .contains(&case.id.to_ascii_uppercase())
            })
            .map(|case| case.id)
            .collect::<Vec<_>>();
        let ok = has_table && missing_tcs.is_empty();
        ReviewTestsCheck {
            required,
            ok,
            has_table,
            missing_tcs,
        }
    }

    /// 代码目录概况：文件数与总字节数，用于交付摘要。
    ///
    /// 新布局下代码目录是用户的项目，必须限制深度与文件数，
    /// 否则在大仓库上统计会拖慢交付。
    pub fn code_summary(&self) -> CodeSummary {
        let root = self.code_dir();
        let mut summary = CodeSummary::default();
        let limits = if self.work_dir.is_some() {
            CodeLimits {
                max_depth: 3,
                max_files: 5000,
            }
        } else {
            CodeLimits {
                max_depth: 5,
                max_files: usize::MAX,
            }
        };
        collect_files(&root, &root, 0, limits, &mut summary);
        summary
    }
}

#[derive(Debug, Clone, Default)]
pub struct CodeSummary {
    pub files: usize,
    pub bytes: u64,
    pub sample: Vec<String>,
}

/// 项目目录里的一个文件；`binary` 为真时前端不提供文本预览，
/// 但 `image` 为真（png/jpg/svg…）可以走图片预览。
#[derive(Debug, Clone, serde::Serialize)]
#[serde(rename_all = "camelCase")]
pub struct CodeFile {
    pub path: String,
    pub size: u64,
    pub binary: bool,
    pub image: bool,
}

/// 按项目根目录的相对路径读取文件（用于 `/api/file/{path}` 这类不带会话 ID 的地址）。
///
/// 在已登记的项目里找第一个存在该文件的项目：`scopes` 由调用方按最近打开排序，
/// 所以同名文件冲突时命中的是最近使用的项目。
pub fn read_asset_in_scopes(
    scopes: &[WorkspaceScope],
    relative: &str,
    max_bytes: u64,
) -> Result<(Vec<u8>, &'static str)> {
    let candidate = Path::new(relative);

    // 绝对路径：必须落在某个已登记项目内，避免变成"读任意文件"的接口。
    if candidate.is_absolute() {
        let target =
            std::fs::canonicalize(candidate).with_context(|| format!("文件不存在：{relative}"))?;
        for scope in scopes.iter().filter(|scope| !scope.legacy) {
            let Ok(root) = std::fs::canonicalize(&scope.path) else {
                continue;
            };
            if target.starts_with(&root) && target.is_file() {
                return read_asset_at(&target, max_bytes);
            }
        }
        bail!("文件不在任何已登记项目内：{relative}");
    }

    // 相对路径：兼容旧事件，按最近打开的项目优先查找。
    if candidate
        .components()
        .any(|part| matches!(part, std::path::Component::ParentDir))
    {
        bail!("非法的文件路径：{relative}");
    }
    for scope in scopes.iter().filter(|scope| !scope.legacy) {
        if let Ok(path) = resolve_under(&scope.path, relative) {
            if path.is_file() {
                return read_asset_at(&path, max_bytes);
            }
        }
    }
    bail!("文件不存在：{relative}");
}

/// 读取单个资源文件：只允许浏览器能直接打开的类型，限制大小。
fn read_asset_at(path: &Path, max_bytes: u64) -> Result<(Vec<u8>, &'static str)> {
    let mime = asset_mime(path)
        .with_context(|| format!("不支持直接打开的文件类型：{}", path.display()))?;
    let meta =
        std::fs::metadata(path).with_context(|| format!("读取文件信息失败：{}", path.display()))?;
    if meta.len() > max_bytes {
        bail!("文件过大：{} 字节，超过 {} 字节上限", meta.len(), max_bytes);
    }
    let bytes = std::fs::read(path).with_context(|| format!("读取文件失败：{}", path.display()))?;
    Ok((bytes, mime))
}

/// 在指定根目录下解析相对路径，拒绝绝对路径与 `..` 越界。
fn resolve_under(root: &Path, relative: &str) -> Result<PathBuf> {
    let rel = Path::new(relative);
    if rel.is_absolute()
        || rel
            .components()
            .any(|part| matches!(part, std::path::Component::ParentDir))
    {
        bail!("非法的文件路径：{relative}");
    }
    let base =
        std::fs::canonicalize(root).with_context(|| format!("目录不存在：{}", root.display()))?;
    let target =
        std::fs::canonicalize(base.join(rel)).with_context(|| format!("文件不存在：{relative}"))?;
    if !target.starts_with(&base) {
        bail!("非法的文件路径：{relative}");
    }
    Ok(target)
}

/// 功能名 → 目录片段：去掉路径分隔符与 Windows 非法字符，空白压成 `-`。
/// 保留中文（目录要给人看），只清理会破坏路径的字符。
fn feature_slug(raw: &str) -> String {
    let mut out = String::new();
    for ch in raw.trim().chars() {
        match ch {
            '\\' | '/' | ':' | '*' | '?' | '"' | '<' | '>' | '|' => out.push('-'),
            c if c.is_whitespace() => out.push('-'),
            c if (c as u32) < 0x20 => out.push('-'),
            c => out.push(c),
        }
    }
    let mut slug = String::new();
    for ch in out.chars() {
        if ch == '-' && slug.ends_with('-') {
            continue;
        }
        slug.push(ch);
    }
    let slug = slug.trim_matches(|c| c == '-' || c == '.').to_string();
    let capped: String = slug.chars().take(40).collect();
    if capped.trim().is_empty() {
        "原型".to_string()
    } else {
        capped
    }
}

fn is_html_file(path: &Path) -> bool {
    path.extension()
        .map(|ext| {
            let ext = ext.to_ascii_lowercase();
            ext == "html" || ext == "htm"
        })
        .unwrap_or(false)
}

/// 目录里是否至少有一个非空 HTML 文件。
fn dir_has_html(dir: &Path) -> bool {
    let Ok(entries) = std::fs::read_dir(dir) else {
        return false;
    };
    entries
        .flatten()
        .any(|entry| is_html_file(&entry.path()) && file_is_non_empty(&entry.path(), 50))
}

/// 浏览器可直接打开的资源：图片 + HTML/CSS/JS/JSON/文本。
fn asset_mime(path: &Path) -> Option<&'static str> {
    if let Some(mime) = image_mime(path) {
        return Some(mime);
    }
    let ext = path.extension()?.to_string_lossy().to_ascii_lowercase();
    Some(match ext.as_str() {
        "html" | "htm" => "text/html; charset=utf-8",
        "css" => "text/css; charset=utf-8",
        "js" | "mjs" => "text/javascript; charset=utf-8",
        "json" => "application/json; charset=utf-8",
        "txt" | "md" => "text/plain; charset=utf-8",
        _ => return None,
    })
}

/// 按扩展名判断图片并给出 MIME 类型。
fn image_mime(path: &Path) -> Option<&'static str> {
    let ext = path.extension()?.to_string_lossy().to_ascii_lowercase();
    Some(match ext.as_str() {
        "png" => "image/png",
        "jpg" | "jpeg" => "image/jpeg",
        "gif" => "image/gif",
        "webp" => "image/webp",
        "bmp" => "image/bmp",
        "ico" => "image/x-icon",
        "svg" => "image/svg+xml",
        "avif" => "image/avif",
        _ => return None,
    })
}

/// 按**文件头魔数**识别图片，返回（扩展名, MIME）。
///
/// 粘贴上传只能用这个判断，不能信客户端给的 Content-Type：模型要真实解码图片，
/// 内容与扩展名对不上会直接报错，而错误写到会话目录里又很难排查。
/// 只收 PM 视觉模型确定支持的四种；SVG 是文本伪装，一律拒绝。
pub fn detect_image(bytes: &[u8]) -> Option<(&'static str, &'static str)> {
    const PNG: &[u8] = &[0x89, b'P', b'N', b'G', 0x0D, 0x0A, 0x1A, 0x0A];
    if bytes.starts_with(PNG) {
        return Some(("png", "image/png"));
    }
    if bytes.starts_with(&[0xFF, 0xD8, 0xFF]) {
        return Some(("jpg", "image/jpeg"));
    }
    if bytes.starts_with(b"GIF87a") || bytes.starts_with(b"GIF89a") {
        return Some(("gif", "image/gif"));
    }
    // RIFF....WEBP
    if bytes.len() >= 12 && bytes.starts_with(b"RIFF") && &bytes[8..12] == b"WEBP" {
        return Some(("webp", "image/webp"));
    }
    None
}

/// 二进制判定：前 8KB 出现 NUL 字节就当二进制。
fn looks_binary(bytes: &[u8]) -> bool {
    bytes.iter().take(8192).any(|byte| *byte == 0)
}

fn looks_binary_file(path: &Path) -> bool {
    use std::io::Read;
    let Ok(mut file) = std::fs::File::open(path) else {
        return false;
    };
    let mut head = vec![0u8; 8192];
    let read = file.read(&mut head).unwrap_or(0);
    looks_binary(&head[..read])
}

/// 会话内可预览的文件条目。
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

/// 从一段用例正文里提取 `AC-<数字>` 编号（正文里可能多处出现，去重），
/// 并记下是否写了「对应：…」——没有 ACCEPTANCE.md 时对应项可以是任务书验收条目。
fn attach_case_acs(case: &mut TestCaseItem, block: &str) {
    let upper = block.to_ascii_uppercase();
    let mut rest = upper.as_str();
    while let Some(pos) = rest.find("AC-") {
        let after = &rest[pos + 3..];
        let number: String = after.chars().take_while(|c| c.is_ascii_digit()).collect();
        if number.is_empty() {
            rest = after;
            continue;
        }
        let id = format!("AC-{number}");
        if !case.acs.iter().any(|ac| ac.eq_ignore_ascii_case(&id)) {
            case.acs.push(id);
        }
        rest = &after[number.len()..];
    }
    case.mapped = block.lines().any(|line| {
        line.find("对应").is_some_and(|pos| {
            line[pos + "对应".len()..]
                .trim_start_matches(['：', ':', ' ', '\t', '*'])
                .trim()
                .chars()
                .any(|c| !c.is_whitespace())
        })
    });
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

/// 代码统计的边界：项目目录可能是任意仓库，不能无限递归。
#[derive(Debug, Clone, Copy)]
struct CodeLimits {
    max_depth: usize,
    max_files: usize,
}

/// 统计代码规模时跳过的目录：构建产物、依赖与调度器自己的元数据。
const SKIP_DIRS: [&str; 14] = [
    "node_modules",
    ".git",
    "dist",
    "build",
    "target",
    ".venv",
    "venv",
    "__pycache__",
    ".next",
    ".nuxt",
    ".idea",
    ".vscode",
    "vendor",
    META_DIR,
];

fn collect_files(
    dir: &Path,
    root: &Path,
    depth: usize,
    limits: CodeLimits,
    summary: &mut CodeSummary,
) {
    if depth > limits.max_depth || summary.files >= limits.max_files {
        return;
    }
    let Ok(entries) = std::fs::read_dir(dir) else {
        return;
    };
    for entry in entries.flatten() {
        if summary.files >= limits.max_files {
            return;
        }
        let path = entry.path();
        let name = entry.file_name().to_string_lossy().to_string();
        if SKIP_DIRS.contains(&name.as_str()) {
            continue;
        }
        let Ok(ft) = entry.file_type() else { continue };
        if ft.is_dir() {
            collect_files(&path, root, depth + 1, limits, summary);
        } else if ft.is_file() {
            summary.files += 1;
            if let Ok(meta) = entry.metadata() {
                summary.bytes += meta.len();
            }
            if summary.sample.len() < 12 {
                // 相对代码目录展示，嵌套文件才不会只剩文件名。
                if let Ok(rel) = path.strip_prefix(root) {
                    summary
                        .sample
                        .push(rel.display().to_string().replace('\\', "/"));
                }
            }
        }
    }
}

/// 统计 ACCEPTANCE.md 里的 AC 编号条目（如 `- AC-3：...`，也接受 `## AC-3：...` 标题）。
pub fn count_ac_items(path: &Path) -> usize {
    let Ok(text) = std::fs::read_to_string(path) else {
        return 0;
    };
    let mut count = 0;
    let mut seen = Vec::new();
    for line in text.lines() {
        let trimmed = line.trim_start_matches(['-', '*', '|', '#', ' ', '\t']);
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

/// 从验收标准里提取 `AC-<数字>` 条目，支持列表、表格和 Markdown 标题三种写法。
fn parse_acceptance_items(path: &Path) -> Vec<AcceptanceItem> {
    let Ok(text) = std::fs::read_to_string(path) else {
        return Vec::new();
    };
    let mut items: Vec<AcceptanceItem> = Vec::new();
    for line in text.lines() {
        let trimmed = line
            .trim()
            .trim_start_matches(['-', '*', '|', '#', ' ', '\t'])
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
            "- AC-1：xxx\n- AC-2：yyy\n* AC-2：重复\n| AC-3 | zzz |\n## AC-4：标题写法\n### AC-5：三级标题\n## AC-4：重复标题\n无编号 AC 行\n",
        )
        .unwrap();
        assert_eq!(count_ac_items(&file), 5);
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
            assert!(base.join(id).join("docs").is_dir());
        }
        let _ = std::fs::remove_dir_all(&base);
    }

    #[test]
    fn new_task_uses_flat_docs_dir() {
        let base = std::env::temp_dir().join(format!("ai-team-create-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&base);
        let ws = TaskWorkspace::create(&base, Some("test")).unwrap();
        assert_eq!(ws.docs_relative(), "docs");
        assert!(ws.docs_dir().is_dir());
        assert_eq!(ws.report_relative(), "report");
        assert!(ws.report_dir().is_dir());
        assert!(ws.review_path(1).ends_with("report/REVIEW-1.md"));
        let mixed = format!(
            "{}/report/REVIEW-1.md",
            ws.root.display().to_string().replace('\\', "/")
        );
        assert_eq!(ws.relative_display(&mixed), "report/REVIEW-1.md");
        let lower_drive = format!("{}{}", &mixed[..1].to_lowercase(), &mixed[1..]);
        assert_eq!(ws.relative_display(&lower_drive), "report/REVIEW-1.md");
        assert_eq!(
            ws.relative_display("C:/other/report/REVIEW-1.md"),
            "report/REVIEW-1.md"
        );
        let _ = std::fs::remove_dir_all(&base);
    }

    /// 派工单固定写在 `assign/ASSIGN.md`，写新的之前把旧的归档成 `ASSIGN-001.md`。
    #[test]
    fn assignment_is_rewritten_and_previous_one_archived() {
        let base = std::env::temp_dir().join(format!("ai-team-assign-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&base);
        let ws = TaskWorkspace::create(&base, Some("test")).unwrap();

        assert!(
            ws.archive_assign().unwrap().is_none(),
            "没有旧派工单时不应归档"
        );
        ws.write_assign("task-1", "标题", "目标：改按钮", "小改动")
            .unwrap();
        assert!(ws.assign_path().is_file());
        assert!(ws.assign_display().ends_with("ASSIGN.md"));

        let archived = ws.archive_assign().unwrap().expect("旧派工单应被归档");
        assert!(archived.ends_with("assign/ASSIGN-001.md"));
        assert!(!ws.assign_path().is_file());

        ws.write_assign("task-1", "标题", "目标：再改一次", "")
            .unwrap();
        let text = std::fs::read_to_string(ws.assign_path()).unwrap();
        assert!(text.contains("再改一次"));
        assert!(!text.contains("派发理由"), "没有理由时不该写空的理由段");

        let _ = std::fs::remove_dir_all(&base);
    }

    /// 旧布局回落：新目录没有产物但旧目录（task 内 `prototype/`）有非空 html 时，
    /// 视为旧会话产物直接通过，不强制补交接包。
    #[test]
    fn prototype_pack_falls_back_to_legacy_dir() {
        let base =
            std::env::temp_dir().join(format!("ai-team-proto-legacy-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&base);
        std::fs::create_dir_all(&base).unwrap();
        let ws = TaskWorkspace::create_in(&base, 1, None, Some("t")).unwrap();

        // 新目录与旧目录都没有产物：不通过。
        assert!(!ws.validate_prototype_pack().ok);

        // 只有空 html 也不算数。
        std::fs::create_dir_all(ws.legacy_prototype_dir()).unwrap();
        std::fs::write(ws.legacy_prototype_dir().join("index.html"), "<p></p>").unwrap();
        assert!(!ws.validate_prototype_pack().ok, "内容过短的 html 不应算数");

        // 旧目录有实质 html：回落通过，不要求交接包其余文件。
        std::fs::write(
            ws.legacy_prototype_dir().join("index.html"),
            "<!DOCTYPE html><html><body><h1>旧版原型</h1></body></html>",
        )
        .unwrap();
        let report = ws.validate_prototype_pack();
        assert!(report.ok, "旧布局应回落通过：{}", report.describe());

        let _ = std::fs::remove_dir_all(&base);
    }

    /// 新布局：原型直接写在项目 `docs/prototype/`，用户能在项目里找到。
    #[test]
    fn prototype_lives_in_project_docs_for_new_layout() {
        let base = std::env::temp_dir().join(format!("ai-team-proto-new-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&base);
        std::fs::create_dir_all(&base).unwrap();
        let ws = TaskWorkspace::create_in(&base, 1, None, Some("t")).unwrap();
        assert_eq!(ws.prototype_dir(), base.join("docs").join("prototype"));

        std::fs::create_dir_all(ws.prototype_dir()).unwrap();
        std::fs::write(
            ws.prototype_dir().join("index.html"),
            "<!DOCTYPE html><html><body><h1>原型首页</h1><p>用于校验的示例内容</p></body></html>",
        )
        .unwrap();
        std::fs::write(ws.prototype_dir().join("common.css"), "body{margin:0}").unwrap();

        assert_eq!(
            ws.prototype_entry_in(&ws.prototype_dir()).as_deref(),
            Some("index.html")
        );
        let files = ws.prototype_files_in(&ws.prototype_dir());
        assert_eq!(files.len(), 1);
        assert!(files[0].starts_with("code:"), "项目内文件带 code: 前缀");
        assert!(
            files[0].ends_with("/docs/prototype/index.html"),
            "绝对路径以项目内的 docs/prototype 结尾：{}",
            files[0]
        );
        let _ = std::fs::remove_dir_all(&base);
    }

    /// DESIGN.md 测试夹具：八个章节标题齐全，字节数超过下限。
    fn design_md_fixture() -> String {
        [
            "# 原型设计说明 v1.0",
            "## 1. 页面清单",
            "| 文件名 | 页面名 | 对应 F 编号 | 对应 AC 编号 | 本期是否实现 |",
            "| --- | --- | --- | --- | --- |",
            "| home.html | 主页 | F-1 | AC-1 | 是 |",
            "## 2. 设计令牌",
            "| 令牌名 | 取值 | 用途 |",
            "| --- | --- | --- |",
            "| --color-primary | #356AE6 | 主色 |",
            "## 3. 组件清单",
            "按钮：默认 / 悬停 / 选中 / 禁用 / 焦点，圆角 8px。",
            "## 4. 页面结构与布局",
            "页头 / 侧栏 / 主内容，主内容独立滚动，整页不滚动；本期仅桌面。",
            "## 5. 交互与状态矩阵",
            "| INT-1 | 新增按钮 | 点击 | 打开弹窗 | 弹窗可见 | home |",
            "## 6. 文案清单",
            "按钮「新增」、空状态「暂无数据」。",
            "## 7. 素材与图标",
            "全部为占位。",
            "## 8. 假设、不做范围与变更记录",
            "本期不做移动端；v1.0（2026-01-01）：初版。",
        ]
        .join("\n")
    }

    /// 交接包校验：三件套缺一不可、章节齐全、页面带 @page 机读行。
    #[test]
    fn prototype_pack_validation_requires_full_handoff() {
        let base = std::env::temp_dir().join(format!("ai-team-proto-pack-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&base);
        let ws = TaskWorkspace::create(&base, Some("test")).unwrap();
        std::fs::create_dir_all(ws.prototype_dir()).unwrap();

        // 全缺：空目录。
        let report = ws.validate_prototype_pack();
        assert!(!report.ok);
        assert!(report.missing_html && report.missing_tokens && report.missing_design);

        // 有页面但缺 DESIGN.md 与 tokens.css。
        std::fs::write(
            ws.prototype_dir().join("home.html"),
            "<!-- @page home | F-1 | AC-1 --><html><body>主页</body></html>",
        )
        .unwrap();
        let report = ws.validate_prototype_pack();
        assert!(!report.ok);
        assert!(report.missing_tokens && report.missing_design);

        // 全齐：通过。
        std::fs::write(
            ws.prototype_dir().join("index.html"),
            "<!DOCTYPE html><html><body><h1>主页</h1></body></html>",
        )
        .unwrap();
        std::fs::write(
            ws.prototype_dir().join("tokens.css"),
            ":root{--color-primary:#356AE6}",
        )
        .unwrap();
        std::fs::write(ws.prototype_dir().join("DESIGN.md"), design_md_fixture()).unwrap();
        let report = ws.validate_prototype_pack();
        assert!(report.ok, "应通过：{}", report.describe());

        // 缺章节。
        let broken = design_md_fixture().replace("## 5. 交互与状态矩阵", "## 5. 交互");
        std::fs::write(ws.prototype_dir().join("DESIGN.md"), broken).unwrap();
        let report = ws.validate_prototype_pack();
        assert!(!report.ok);
        assert!(
            report
                .missing_sections
                .iter()
                .any(|s| s.contains("交互与状态矩阵"))
        );

        // 页面缺 @page 机读行。
        std::fs::write(ws.prototype_dir().join("DESIGN.md"), design_md_fixture()).unwrap();
        std::fs::write(
            ws.prototype_dir().join("home.html"),
            "<html><body>主页</body><p>这里是一些用于撑过最小体量检查的说明文字内容。</p></html>",
        )
        .unwrap();
        let report = ws.validate_prototype_pack();
        assert!(!report.ok);
        assert!(report.pages_without_tag.contains(&"home.html".to_string()));

        let _ = std::fs::remove_dir_all(&base);
    }

    /// prototype_files 追加设计说明与令牌文件，入口排最前、令牌排最后。
    #[test]
    fn prototype_files_includes_design_spec_and_tokens() {
        let base = std::env::temp_dir().join(format!("ai-team-proto-files-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&base);
        let ws = TaskWorkspace::create(&base, Some("test")).unwrap();
        std::fs::create_dir_all(ws.prototype_dir()).unwrap();
        std::fs::write(
            ws.prototype_dir().join("index.html"),
            "<!DOCTYPE html><html><body><h1>主页</h1></body></html>",
        )
        .unwrap();
        std::fs::write(ws.prototype_dir().join("DESIGN.md"), design_md_fixture()).unwrap();
        std::fs::write(
            ws.prototype_dir().join("tokens.css"),
            ":root{--color-primary:#356AE6}",
        )
        .unwrap();

        let files = ws.prototype_files_in(&ws.prototype_dir());
        assert!(files.iter().any(|f| f.ends_with("DESIGN.md")));
        assert!(files.iter().any(|f| f.ends_with("tokens.css")));
        assert!(files[0].ends_with("index.html"), "入口在前：{files:?}");
        assert!(
            files.last().unwrap().ends_with("tokens.css"),
            "令牌最后：{files:?}"
        );

        let _ = std::fs::remove_dir_all(&base);
    }

    /// 每轮原型独占一个目录：`<yyyyMMdd>-<功能名>`，同日同名追加序号，绝不覆盖。
    #[test]
    fn prototype_run_dir_is_per_run_and_deduplicated() {
        let base = std::env::temp_dir().join(format!("ai-team-proto-run-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&base);
        std::fs::create_dir_all(&base).unwrap();
        let ws = TaskWorkspace::create_in(&base, 1, None, Some("t")).unwrap();

        let first = ws.new_prototype_dir("首页轮播图");
        let name = first.file_name().unwrap().to_string_lossy().to_string();
        let date = &name[..8];
        assert!(
            date.chars().all(|c| c.is_ascii_digit()),
            "目录名以 8 位日期开头：{name}"
        );
        assert!(name.ends_with("-首页轮播图"), "目录名带功能名：{name}");
        assert!(first.starts_with(ws.prototype_dir()), "落在原型根下");

        // 上一轮目录已存在时，本轮换序号，不覆盖。
        std::fs::create_dir_all(&first).unwrap();
        let second = ws.new_prototype_dir("首页轮播图");
        assert_ne!(first, second, "两轮必须是两个目录");
        assert!(
            second
                .file_name()
                .unwrap()
                .to_string_lossy()
                .ends_with("-首页轮播图-2")
        );

        let _ = std::fs::remove_dir_all(&base);
    }

    /// 功能名里的路径分隔符与非法字符会被清理，中文保留。
    #[test]
    fn feature_slug_keeps_chinese_and_drops_path_chars() {
        assert_eq!(feature_slug("首页轮播图"), "首页轮播图");
        let cleaned = feature_slug("../首页/轮播:图 ");
        assert!(!cleaned.contains('/') && !cleaned.contains('\\') && !cleaned.contains(':'));
        assert!(cleaned.contains("首页"), "中文要保留：{cleaned}");
        assert_eq!(feature_slug("   "), "原型", "空功能名有兜底");
    }

    /// 校验与文件列表只看传入的那一轮目录，不受同项目其他原型目录影响。
    #[test]
    fn prototype_checks_are_scoped_to_one_run_dir() {
        let base = std::env::temp_dir().join(format!("ai-team-proto-scope-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&base);
        std::fs::create_dir_all(&base).unwrap();
        let ws = TaskWorkspace::create_in(&base, 1, None, Some("t")).unwrap();

        let good = ws.prototype_dir().join("20261111-首页轮播图");
        std::fs::create_dir_all(&good).unwrap();
        std::fs::write(
            good.join("index.html"),
            "<!DOCTYPE html><html><body><h1>首页</h1></body></html>",
        )
        .unwrap();
        std::fs::write(good.join("tokens.css"), ":root{--c:#111}").unwrap();
        std::fs::write(good.join("DESIGN.md"), design_md_fixture()).unwrap();

        // 另一个目录只有半套文件，不该影响上面那一轮的判定。
        let half = ws.prototype_dir().join("20261111-订单列表");
        std::fs::create_dir_all(&half).unwrap();
        std::fs::write(half.join("index.html"), "<html><body>x</body></html>").unwrap();

        let good_report = ws.validate_prototype_pack_in(&good);
        assert!(good_report.ok, "{}", good_report.describe());
        let half_report = ws.validate_prototype_pack_in(&half);
        assert!(!half_report.ok);
        assert!(half_report.missing_tokens && half_report.missing_design);

        let files = ws.prototype_files_in(&good);
        assert_eq!(files.len(), 3, "只列本轮三个文件：{files:?}");
        assert!(files[0].ends_with("index.html"));

        let _ = std::fs::remove_dir_all(&base);
    }

    /// `/api/file/{path}` 按相对项目根的路径找文件；同名时最近打开的项目优先。
    #[test]
    fn project_file_lookup_uses_relative_path_and_recent_scope_first() {
        let base = std::env::temp_dir().join(format!("ai-team-file-scope-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&base);
        let older = base.join("older");
        let newer = base.join("newer");
        std::fs::create_dir_all(older.join("docs/prototype")).unwrap();
        std::fs::create_dir_all(newer.join("docs/prototype")).unwrap();
        std::fs::write(older.join("docs/prototype/index.html"), "<h1>older</h1>").unwrap();
        std::fs::write(newer.join("docs/prototype/index.html"), "<h1>newer</h1>").unwrap();

        let scopes = vec![
            WorkspaceScope {
                workspace_id: "ws-2".to_string(),
                name: "newer".to_string(),
                meta: newer.join(".ai-team"),
                path: newer.clone(),
                legacy: false,
            },
            WorkspaceScope {
                workspace_id: "ws-1".to_string(),
                name: "older".to_string(),
                meta: older.join(".ai-team"),
                path: older.clone(),
                legacy: false,
            },
        ];

        let (bytes, mime) =
            read_asset_in_scopes(&scopes, "docs/prototype/index.html", 4096).unwrap();
        assert_eq!(mime, "text/html; charset=utf-8");
        assert!(
            String::from_utf8_lossy(&bytes).contains("newer"),
            "最近打开的项目应优先命中"
        );
        assert!(read_asset_in_scopes(&scopes, "../secret.txt", 4096).is_err());
        assert!(read_asset_in_scopes(&scopes, "docs/prototype/missing.html", 4096).is_err());

        // 带项目绝对路径的地址：直接命中对应项目，不再依赖“最近打开”。
        let abs = newer.join("docs/prototype/index.html");
        let abs_text = abs.to_string_lossy().replace('\\', "/");
        let (bytes, _) = read_asset_in_scopes(&scopes, &abs_text, 4096).unwrap();
        assert!(String::from_utf8_lossy(&bytes).contains("newer"));

        // 项目外的绝对路径必须拒绝，避免变成任意文件读取。
        let outside = base.join("outside.html");
        std::fs::write(&outside, "<h1>outside</h1>").unwrap();
        let outside_text = outside.to_string_lossy().replace('\\', "/");
        assert!(
            read_asset_in_scopes(&scopes, &outside_text, 4096).is_err(),
            "项目外的绝对路径必须拒绝"
        );

        let _ = std::fs::remove_dir_all(&base);
    }

    #[test]
    fn agents_validation_requires_entries_and_flow_sections() {
        let base = std::env::temp_dir().join(format!("ai-team-agents-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&base);
        let ws = TaskWorkspace::create(&base, Some("test")).unwrap();
        std::fs::create_dir_all(ws.code_dir()).unwrap();

        // 没有文件：不通过，且原因指向缺失路径。
        let report = ws.validate_agents_md();
        assert!(!report.ok);
        assert!(report.describe().contains("文件不存在"));

        // 只有标题、缺「入口」和「主要流程」：不通过。
        std::fs::write(
            ws.agents_md_path(),
            "# AGENTS.md\n\n## 1. 概览\n\n一个用来验证校验规则的项目。\n\n## 2. 命令\n\n无。\n",
        )
        .unwrap();
        let report = ws.validate_agents_md();
        assert!(!report.ok);
        assert!(report.missing_sections.iter().any(|item| item == "入口"));
        assert!(
            report
                .missing_sections
                .iter()
                .any(|item| item == "主要流程")
        );

        // 章节齐全且体量达标：通过。
        let body = "# AGENTS.md\n\n## 1. 概览\n\n一个给测试用的项目，用来验证说明书的校验规则。\n\n\
                    ## 2. 命令\n\n| 用途 | 命令 |\n| --- | --- |\n| 测试 | `cargo test` |\n\n\
                    ## 3. 目录结构\n\n`src/` 放源码。\n\n\
                    ## 4. 入口\n\n| 类型 | 位置 |\n| --- | --- |\n| 进程入口 | `src/main.rs:1` |\n\n\
                    ## 5. 主要流程\n\n1. `src/main.rs:1` `main` 启动服务。\n\n\
                    ## 6. 数据与状态\n\n无。\n\n## 7. 编码约定\n\n无。\n\n\
                    ## 8. 改代码注意\n\n无。\n\n## 9. 其他上下文文件\n\n无。\n";
        std::fs::write(ws.agents_md_path(), body).unwrap();
        let report = ws.validate_agents_md();
        assert!(report.ok, "{}", report.describe());
        assert!(ws.agents_md_path().ends_with(AGENTS_FILE_NAME));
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
    fn commit_paths_commits_only_given_files_in_project_repo() {
        let base = std::env::temp_dir().join(format!("ai-team-git-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&base);
        std::fs::create_dir_all(&base).unwrap();
        let init = Command::new("git")
            .arg("-C")
            .arg(&base)
            .args(["init", "-q"])
            .status()
            .unwrap();
        assert!(init.success());
        std::fs::write(base.join("README.md"), "# test\n").unwrap();
        std::fs::write(base.join("other.txt"), "keep\n").unwrap();
        let ws = TaskWorkspace {
            task_id: "task-1".to_string(),
            root: base.join(META_DIR).join("task-1"),
            work_dir: Some(base.clone()),
            workspace_id: None,
        };
        std::fs::create_dir_all(&ws.root).unwrap();

        let message = "fix(list): 试题列表补上按科目筛选";
        let hash = ws.commit_paths(message, &[base.join("README.md")]).unwrap();
        assert!(!hash.trim().is_empty());

        let subject = Command::new("git")
            .arg("-C")
            .arg(&base)
            .args(["log", "-1", "--pretty=%s"])
            .output()
            .unwrap();
        assert_eq!(
            String::from_utf8_lossy(&subject.stdout).trim(),
            message,
            "提交说明必须原样用调用方给的 comment，不许再拼时间戳"
        );

        let out = Command::new("git")
            .arg("-C")
            .arg(&base)
            .args(["show", "--name-only", "--pretty=format:"])
            .output()
            .unwrap();
        let files = String::from_utf8_lossy(&out.stdout);
        assert!(files.contains("README.md"));
        assert!(!files.contains("other.txt"), "无关文件不应被提交");
        // 会话数据目录里不会再建仓库。
        assert!(!ws.root.join(".git").exists());
        let _ = std::fs::remove_dir_all(&base);
    }

    #[test]
    fn commit_paths_refuses_non_repo_without_init() {
        let base = std::env::temp_dir().join(format!("ai-team-git-norepo-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&base);
        std::fs::create_dir_all(&base).unwrap();
        let ws = TaskWorkspace {
            task_id: "task-1".to_string(),
            root: base.join(META_DIR).join("task-1"),
            work_dir: Some(base.clone()),
            workspace_id: None,
        };
        let err = ws.commit_paths("x", &[base.join("README.md")]).unwrap_err();
        assert!(format!("{err:#}").contains("不是 git 仓库"));
        assert!(!base.join(".git").exists(), "不应偷偷 git init");
        let _ = std::fs::remove_dir_all(&base);
    }

    #[test]
    fn snapshot_diff_only_reports_touched_files() {
        let base = std::env::temp_dir().join(format!("ai-team-snap-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&base);
        std::fs::create_dir_all(base.join("docs")).unwrap();
        std::fs::write(base.join("docs/a.md"), "old").unwrap();
        std::fs::write(base.join("keep.txt"), "keep").unwrap();
        let baseline = snapshot_tree(&base).unwrap();

        std::fs::write(base.join("docs/a.md"), "old but much longer now").unwrap();
        std::fs::write(base.join("docs/b.md"), "new").unwrap();

        let changed = changed_paths(&base, &baseline).unwrap();
        let names: Vec<String> = changed
            .iter()
            .map(|path| {
                path.strip_prefix(&base)
                    .unwrap()
                    .to_string_lossy()
                    .replace('\\', "/")
            })
            .collect();
        assert_eq!(
            names,
            vec!["docs/a.md".to_string(), "docs/b.md".to_string()]
        );
        let _ = std::fs::remove_dir_all(&base);
    }

    #[test]
    fn code_entries_skip_internal_and_flag_binary() {
        let base = std::env::temp_dir().join(format!("ai-team-code-list-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&base);
        std::fs::create_dir_all(base.join(".git")).unwrap();
        std::fs::create_dir_all(base.join(META_DIR).join("task-1")).unwrap();
        std::fs::create_dir_all(base.join("node_modules")).unwrap();
        std::fs::write(base.join("a.txt"), "hello\n").unwrap();
        std::fs::write(base.join("bin.dat"), [0u8, 1, 2, 3]).unwrap();
        std::fs::write(base.join(".git/config"), "x").unwrap();
        std::fs::write(base.join(META_DIR).join("state.json"), "{}").unwrap();
        std::fs::write(base.join("node_modules/x.js"), "x").unwrap();

        let ws = TaskWorkspace {
            task_id: "task-1".to_string(),
            root: base.join(META_DIR).join("task-1"),
            work_dir: Some(base.clone()),
            workspace_id: None,
        };
        let entries = ws.code_entries(100);
        let paths: Vec<&str> = entries.iter().map(|item| item.path.as_str()).collect();
        assert_eq!(paths, vec!["a.txt", "bin.dat"]);
        assert!(!entries[0].binary);
        assert!(entries[1].binary, "含 NUL 字节应判为二进制");

        assert!(ws.read_code_file("a.txt", 1024).is_ok());
        let err = ws.read_code_file("bin.dat", 1024).unwrap_err();
        assert!(format!("{err:#}").contains("二进制文件不支持预览"));
        assert!(ws.read_code_file("../secret.txt", 1024).is_err());

        std::fs::write(base.join("logo.png"), [0x89u8, 0x50, 0x4E, 0x47]).unwrap();
        let entries = ws.code_entries(100);
        let icon = entries
            .iter()
            .find(|item| item.path == "logo.png")
            .expect("图片应出现在列表里");
        assert!(icon.image);
        assert!(!icon.binary, "图片不算不可预览的二进制");
        let (bytes, mime) = ws.read_code_asset("logo.png", 1024).unwrap();
        assert_eq!(mime, "image/png");
        assert_eq!(bytes.len(), 4);
        let (_, text_mime) = ws.read_code_asset("a.txt", 1024).unwrap();
        assert_eq!(text_mime, "text/plain; charset=utf-8");
        assert!(ws.read_code_asset("bin.dat", 1024).is_err(), "二进制拒绝");
        let _ = std::fs::remove_dir_all(&base);
    }

    #[test]
    fn resolve_inside_accepts_task_absolute_paths_but_not_outside() {
        let base = std::env::temp_dir().join(format!("ai-team-resolve-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&base);
        let ws = TaskWorkspace::create(&base, Some("test")).unwrap();
        std::fs::write(ws.dev_report_path(1), "report").unwrap();

        // 相对路径照旧可用。
        assert!(ws.resolve_inside("report/REPORT-1.md").is_ok());
        // artifacts 里存的是绝对路径，前端原样点开也要能读。
        let absolute = ws.dev_report_path(1).display().to_string();
        assert!(ws.resolve_inside(&absolute).is_ok());
        assert_eq!(
            ws.read_text_file(&absolute, 1024).unwrap().0.trim(),
            "report"
        );

        // 越界仍然拒绝：任务目录外的绝对路径、以及带 `..` 的相对路径。
        let outside = base.join("outside.md");
        std::fs::write(&outside, "x").unwrap();
        assert!(ws.resolve_inside(&outside.display().to_string()).is_err());
        assert!(ws.resolve_inside("../outside.md").is_err());
        let _ = std::fs::remove_dir_all(&base);
    }

    #[test]
    fn file_list_shows_numbered_reports_and_hides_working_copy() {
        let base = std::env::temp_dir().join(format!("ai-team-file-list-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&base);
        let ws = TaskWorkspace::create(&base, Some("test")).unwrap();
        std::fs::create_dir_all(ws.root.join("report/iterations/REQ-001")).unwrap();
        // 旧布局的工作副本仍隐藏；编号报告是正式产物，必须展示。
        std::fs::write(ws.dev_report(), "working").unwrap();
        std::fs::write(ws.dev_report_path(1), "first").unwrap();
        std::fs::write(ws.dev_report_path(2), "second").unwrap();
        std::fs::write(ws.root.join("report/DELIVERY.md"), "legacy").unwrap();
        std::fs::write(
            ws.root.join("report/iterations/REQ-001/REPORT.md"),
            "archive",
        )
        .unwrap();
        std::fs::write(ws.delivery_path(), "delivery").unwrap();

        let paths: Vec<String> = ws
            .file_entries()
            .into_iter()
            .map(|file| file.path)
            .collect();
        assert!(!paths.iter().any(|path| path == "report/REPORT.md"));
        assert!(!paths.iter().any(|path| path == "report/DELIVERY.md"));
        assert!(paths.iter().any(|path| path == "report/REPORT-1.md"));
        assert!(paths.iter().any(|path| path == "report/REPORT-2.md"));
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
    fn legacy_iteration_layout_is_read_without_migration() {
        let base = std::env::temp_dir().join(format!("ai-team-report-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&base);
        let ws = TaskWorkspace::create(&base, Some("test")).unwrap();
        // 模拟旧会话：只有 iterations/REQ-001 与 REQ-002，没有扁平 docs 三件套。
        std::fs::create_dir_all(ws.root.join("docs/iterations/REQ-001")).unwrap();
        std::fs::create_dir_all(ws.root.join("docs/iterations/REQ-002")).unwrap();
        std::fs::create_dir_all(ws.root.join("report/iterations/REQ-002")).unwrap();
        std::fs::write(
            ws.root.join("docs/iterations/REQ-002/REQUIREMENT.md"),
            "# 旧需求",
        )
        .unwrap();
        std::fs::write(
            ws.root.join("report/iterations/REQ-002/REVIEW-1.md"),
            "CHECK: PASS",
        )
        .unwrap();

        assert_eq!(ws.docs_relative(), "docs/iterations/REQ-002");
        assert_eq!(ws.report_relative(), "report/iterations/REQ-002");
        assert_eq!(ws.next_review_round(), 2);
        let _ = std::fs::remove_dir_all(&base);
    }

    #[test]
    fn archives_previous_docs_before_new_task() {
        let base = std::env::temp_dir().join(format!("ai-team-archive-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&base);
        let ws = TaskWorkspace::create(&base, Some("test")).unwrap();
        std::fs::write(ws.requirement_doc(), "# 第一轮需求").unwrap();
        std::fs::write(ws.acceptance_doc(), "- AC-1：旧功能").unwrap();

        let archived = ws.archive_docs().unwrap().expect("应该产生归档目录");
        assert!(archived.join("REQUIREMENT.md").is_file());
        assert!(archived.join("ACCEPTANCE.md").is_file());
        assert!(ws.archive_docs().is_ok(), "重复归档不应报错");
        let _ = std::fs::remove_dir_all(&base);
    }

    #[test]
    fn parses_acceptance_items() {
        let root = std::env::temp_dir().join(format!("ai-team-accept-{}", std::process::id()));
        std::fs::create_dir_all(root.join("docs")).unwrap();
        std::fs::write(
            root.join("docs/ACCEPTANCE.md"),
            "- AC-1：输入为空时不能添加\n| AC-2 | 刷新后数据仍在 |\n* AC-2：重复\n## AC-3：标题写法也要能解析\n",
        )
        .unwrap();
        let ws = TaskWorkspace {
            task_id: "test".to_string(),
            root: root.clone(),
            work_dir: None,
            workspace_id: None,
        };
        let items = ws.acceptance_items();
        assert_eq!(items.len(), 3);
        assert_eq!(items[0].id, "AC-1");
        assert_eq!(items[0].text, "输入为空时不能添加");
        assert_eq!(items[1].id, "AC-2");
        assert_eq!(items[1].text, "刷新后数据仍在");
        assert_eq!(items[2].id, "AC-3");
        assert_eq!(items[2].text, "标题写法也要能解析");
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
            work_dir: None,
            workspace_id: None,
        };
        assert_eq!(ws.next_review_round(), 4);
        let _ = std::fs::remove_dir_all(&root);
    }

    #[test]
    fn next_dev_report_round_skips_existing_reports() {
        let root = std::env::temp_dir().join(format!("ai-team-devreport-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&root);
        std::fs::create_dir_all(root.join("report")).unwrap();
        std::fs::write(root.join("report/REPORT-1.md"), "one").unwrap();
        std::fs::write(root.join("report/REPORT-2.md"), "two").unwrap();
        std::fs::write(root.join("report/REPORT.md"), "legacy").unwrap();
        std::fs::write(root.join("report/REPORT-x.md"), "ignored").unwrap();
        let ws = TaskWorkspace {
            task_id: "test".to_string(),
            root: root.clone(),
            work_dir: None,
            workspace_id: None,
        };
        assert_eq!(ws.next_dev_report_round(), 3);
        let _ = std::fs::remove_dir_all(&root);
    }

    #[test]
    fn dev_report_paths_are_numbered_under_report_dir() {
        let root =
            std::env::temp_dir().join(format!("ai-team-devreport-path-{}", std::process::id()));
        let ws = TaskWorkspace {
            task_id: "test".to_string(),
            root: root.clone(),
            work_dir: None,
            workspace_id: None,
        };
        assert_eq!(ws.dev_report_relative(2), "report/REPORT-2.md");
        assert!(ws.dev_report_path(2).ends_with("report/REPORT-2.md"));
        assert!(ws.dev_report_display(2).ends_with("REPORT-2.md"));
    }

    #[test]
    fn latest_dev_report_prefers_numbered_and_falls_back_to_legacy() {
        let root =
            std::env::temp_dir().join(format!("ai-team-latest-report-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&root);
        std::fs::create_dir_all(root.join("report")).unwrap();
        let ws = TaskWorkspace {
            task_id: "test".to_string(),
            root: root.clone(),
            work_dir: None,
            workspace_id: None,
        };
        // 只有旧布局的单份报告时回退到它。
        std::fs::write(root.join("report/REPORT.md"), "legacy").unwrap();
        assert_eq!(ws.latest_dev_report(), ws.dev_report());
        // 有编号报告时取编号最大的那份。
        std::fs::write(root.join("report/REPORT-2.md"), "two").unwrap();
        std::fs::write(root.join("report/REPORT-5.md"), "five").unwrap();
        assert_eq!(ws.latest_dev_report(), ws.dev_report_path(5));
        // 运行说明优先取第一份；没有第一份时回退最新一份。
        assert_eq!(ws.dev_report_with_run_guide(), ws.dev_report_path(5));
        std::fs::write(root.join("report/REPORT-1.md"), "one").unwrap();
        assert_eq!(ws.dev_report_with_run_guide(), ws.dev_report_path(1));
        let _ = std::fs::remove_dir_all(&root);
    }

    #[test]
    fn create_in_puts_metadata_under_hidden_dir_and_uses_project_as_code_dir() {
        let project = std::env::temp_dir().join(format!("ai-team-work-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&project);
        std::fs::create_dir_all(project.join("src")).unwrap();
        std::fs::write(project.join("src/main.rs"), "fn main() {}").unwrap();

        let ws = TaskWorkspace::create_in(&project, 2, Some("ws-2"), Some("改造项目")).unwrap();
        assert!(ws.task_id.starts_with("task-2-"));
        assert_eq!(ws.root, project.join(META_DIR).join(&ws.task_id));
        // 工作区级共享资源（技能副本等）落在元数据根，不是会话目录里。
        assert_eq!(ws.meta_base(), project.join(META_DIR));
        assert_eq!(ws.code_dir(), project);
        assert_eq!(ws.workspace_id.as_deref(), Some("ws-2"));
        assert!(ws.docs_dir().is_dir());
        assert!(ws.root.join("logs/task.txt").is_file());
        // 元数据不能进用户版本库
        let gitignore = std::fs::read_to_string(project.join(META_DIR).join(".gitignore")).unwrap();
        assert!(gitignore.contains('*'));
        // 项目里没有 code/ 目录被创建
        assert!(!project.join("code").exists());

        // 重新扫描：按 state.json 认会话，并识别出工作目录。
        let mut state = TaskState::new(&ws.task_id, "改造项目", 5);
        state.set_workspace(Some("ws-2"), Some(&display_path(&project)));
        state.save(&ws.state_path()).unwrap();
        let listed = TaskWorkspace::list(&meta_base(&project)).unwrap();
        assert_eq!(listed.len(), 1);
        assert_eq!(listed[0].code_dir(), project);
        let opened = TaskWorkspace::open(&meta_base(&project), &ws.task_id).unwrap();
        assert_eq!(opened.root, ws.root);
        assert_eq!(opened.work_dir.as_deref(), Some(project.as_path()));

        let summary = ws.code_summary();
        assert!(summary.files >= 1);
        assert!(summary.sample.iter().any(|item| item == "src/main.rs"));
        let _ = std::fs::remove_dir_all(&project);
    }

    #[test]
    fn code_summary_skips_metadata_and_dependencies() {
        let project = std::env::temp_dir().join(format!("ai-team-code-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&project);
        std::fs::create_dir_all(project.join("src")).unwrap();
        std::fs::create_dir_all(project.join("node_modules/dep")).unwrap();
        std::fs::create_dir_all(project.join(META_DIR).join("task-1")).unwrap();
        std::fs::write(project.join("src/app.js"), "console.log(1)").unwrap();
        std::fs::write(project.join("node_modules/dep/index.js"), "x").unwrap();
        std::fs::write(project.join(META_DIR).join("task-1/state.json"), "{}").unwrap();

        let ws = TaskWorkspace {
            task_id: "task-1".to_string(),
            root: project.join(META_DIR).join("task-1"),
            work_dir: Some(project.clone()),
            workspace_id: None,
        };
        let summary = ws.code_summary();
        assert_eq!(summary.files, 1);
        assert_eq!(summary.sample, vec!["src/app.js".to_string()]);
        let _ = std::fs::remove_dir_all(&project);
    }

    #[test]
    fn find_task_reports_scope_workspace_id_after_reopen() {
        let project = std::env::temp_dir().join(format!("ai-team-reopen-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&project);
        std::fs::create_dir_all(&project).unwrap();
        let store = crate::store::SettingsStore::new(project.join("db/ai-team.db"));
        let path = display_path(&project);

        let first = store.upsert_workspace(&path, "proj").unwrap();
        // 再登记一个别的目录，让移除后重新打开拿到不同的 ID。
        let _other = store.upsert_workspace("D:/ai-team-other", "other").unwrap();
        let ws = TaskWorkspace::create_in(&project, 1, Some(&first.id), Some("会话")).unwrap();
        let mut state = TaskState::new(&ws.task_id, "会话", 5);
        state.set_workspace(Some(first.id.as_str()), Some(&path));
        state.save(&ws.state_path()).unwrap();

        // 移除记录后重新打开同一目录：会话文件没动，旧 state 里还写着旧 ID。
        assert!(store.remove_workspace(&first.id).unwrap());
        let reopened = store.upsert_workspace(&path, "proj").unwrap();
        assert_ne!(reopened.id, first.id, "重新打开应当拿到新 ID");

        let found =
            find_task(&store, &project.join("no-legacy"), &ws.task_id).expect("应能找回旧会话");
        assert_eq!(found.root, ws.root);
        assert_eq!(
            found.workspace_id.as_deref(),
            Some(reopened.id.as_str()),
            "归属应由扫描到的目录决定，而不是 state.json 里的旧 ID"
        );
        let _ = std::fs::remove_dir_all(&project);
    }

    #[test]
    fn role_signal_tokens_are_distinct_and_persisted() {
        let dir = std::env::temp_dir().join(format!("ai-team-tokens-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let ws = TaskWorkspace::create_in(&dir, 1, None, Some("令牌")).unwrap();
        let pm = ws.ensure_control_token().unwrap();
        let dev = ws.ensure_dev_control_token().unwrap();
        let test = ws.ensure_test_control_token().unwrap();
        assert_ne!(pm, dev);
        assert_ne!(pm, test);
        assert_ne!(dev, test);
        assert!(ws.root.join("control.token").is_file());
        assert!(ws.root.join("control-dev.token").is_file());
        assert!(ws.root.join("control-test.token").is_file());
        assert_eq!(ws.ensure_dev_control_token().unwrap(), dev);
        assert_eq!(ws.ensure_test_control_token().unwrap(), test);
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn canonical_dir_requires_existing_absolute_directory() {
        let dir = std::env::temp_dir().join(format!("ai-team-canon-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let ok = canonical_dir(&dir.display().to_string()).unwrap();
        assert!(ok.is_dir());
        assert!(canonical_dir("relative/path").is_err());
        assert!(canonical_dir(dir.join("missing").to_string_lossy().as_ref()).is_err());
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// 粘贴图片：只按文件头认类型、文件名由服务端生成、连拍两次不会互相覆盖。
    #[test]
    fn pasted_image_is_detected_by_magic_bytes_and_named_by_server() {
        let png = [
            0x89, b'P', b'N', b'G', 0x0D, 0x0A, 0x1A, 0x0A, 0x00, 0x01, 0x02,
        ];
        assert_eq!(detect_image(&png), Some(("png", "image/png")));
        assert_eq!(
            detect_image(&[0xFF, 0xD8, 0xFF, 0xE0, 0x00]),
            Some(("jpg", "image/jpeg"))
        );
        assert_eq!(detect_image(b"GIF89a\x01\x00"), Some(("gif", "image/gif")));
        assert_eq!(
            detect_image(b"RIFF\x24\x00\x00\x00WEBPVP8 "),
            Some(("webp", "image/webp"))
        );
        // 伪装成图片的文本 / SVG 一律拒绝：模型解码会失败。
        assert!(detect_image(b"<svg xmlns=\"http://www.w3.org/2000/svg\"></svg>").is_none());
        assert!(detect_image(b"").is_none());

        let base = std::env::temp_dir().join(format!("ai-team-image-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&base);
        let ws = TaskWorkspace::create(&base, Some("test")).unwrap();

        let first = ws.save_pasted_image(&png).unwrap();
        let second = ws.save_pasted_image(&png).unwrap();
        assert!(first.starts_with("input/images/paste-"));
        assert!(first.ends_with(".png"), "扩展名应由魔数决定：{first}");
        assert_ne!(first, second, "同一秒内的两张图不能互相覆盖");

        // 相对路径能被会话内的读取接口反查回原文件。
        let (bytes, mime) = ws.read_task_asset(&first, 1024 * 1024).unwrap();
        assert_eq!(bytes, png);
        assert_eq!(mime, "image/png");

        // 越界路径照旧拒绝。
        assert!(ws.read_task_asset("../state.json", 1024).is_err());

        assert!(ws.save_pasted_image(b"not an image").is_err());
        let _ = std::fs::remove_dir_all(&base);
    }

    /// 任务书「硬约束」小节：只取到下一个二级标题，空节返回 None。
    #[test]
    fn assign_hard_rules_extracts_only_that_section() {
        let base = std::env::temp_dir().join(format!("ai-team-rules-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&base);
        std::fs::create_dir_all(&base).unwrap();
        let ws = TaskWorkspace {
            task_id: "task-1".to_string(),
            root: base.join(META_DIR).join("task-1"),
            work_dir: Some(base.clone()),
            workspace_id: None,
        };
        std::fs::create_dir_all(ws.assign_dir()).unwrap();
        assert!(ws.assign_hard_rules().is_none());
        std::fs::write(
            ws.assign_path(),
            "# 任务书\n\n## 目标\n做事\n\n## 硬约束\n- 禁止自建工具链\n- 只改 fbs\n\n## 验收\n- AC-1\n",
        )
        .unwrap();
        let rules = ws.assign_hard_rules().expect("应提取硬约束");
        assert!(rules.contains("禁止自建工具链"));
        assert!(rules.contains("只改 fbs"));
        assert!(!rules.contains("AC-1"), "不能把后面的验收一起吞进来");
        let _ = std::fs::remove_dir_all(&base);
    }

    /// 测试报告按 TEST-<n> 编号，和 REVIEW 各自独立计数。
    #[test]
    fn test_reports_are_numbered_under_report_dir() {
        let base = std::env::temp_dir().join(format!("ai-team-testrep-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&base);
        std::fs::create_dir_all(&base).unwrap();
        let ws = TaskWorkspace {
            task_id: "task-1".to_string(),
            root: base.join(META_DIR).join("task-1"),
            work_dir: Some(base.clone()),
            workspace_id: None,
        };
        std::fs::create_dir_all(ws.report_dir()).unwrap();
        assert_eq!(ws.next_test_round(), 1);
        std::fs::write(ws.test_path(1), "# 测试\nCHECK: PASS\n").unwrap();
        std::fs::write(ws.test_path(3), "# 测试\nCHECK: PASS\n").unwrap();
        std::fs::create_dir_all(ws.test_path(9)).unwrap();
        assert_eq!(ws.next_test_round(), 4, "同名目录不能占用测试编号");
        std::fs::write(ws.review_path(2), "# 检查\nCHECK: PASS\n").unwrap();
        assert_eq!(ws.next_test_round(), 4, "REVIEW 不参与 TEST 编号");
        let _ = std::fs::remove_dir_all(&base);
    }

    /// 测试用例：不存在的会话不校验；存在时要求每条 && 每个 AC 都有覆盖；
    /// 检查报告必须逐条落表。
    #[test]
    fn test_cases_require_ac_coverage_and_review_table() {
        let base = std::env::temp_dir().join(format!("ai-team-tests-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&base);
        std::fs::create_dir_all(&base).unwrap();
        let ws = TaskWorkspace {
            task_id: "task-1".to_string(),
            root: base.join(META_DIR).join("task-1"),
            work_dir: Some(base.clone()),
            workspace_id: None,
        };
        std::fs::create_dir_all(ws.docs_dir()).unwrap();
        assert!(!ws.validate_tests().exists, "没有文件时不算不合格");

        std::fs::write(
            ws.acceptance_doc(),
            "- AC-1：登录成功\n- AC-2：登录失败有提示\n",
        )
        .unwrap();
        std::fs::write(
            ws.tests_path(),
            "# 测试用例\n\n- TC-1：登录成功\n  对应：AC-1\n  前置：无\n  步骤：点登录\n  预期：进首页\n  证据：截图\n",
        )
        .unwrap();
        let report = ws.validate_tests();
        assert!(report.exists && !report.ok);
        assert!(
            report.problems.iter().any(|p| p.contains("AC-2")),
            "必须报出未覆盖的 AC：{:?}",
            report.problems
        );

        std::fs::write(
            ws.tests_path(),
            "# 测试用例\n\n- TC-1：登录成功\n  对应：AC-1\n\n- TC-2：登录失败\n  对应：AC-2\n",
        )
        .unwrap();
        let report = ws.validate_tests();
        assert!(report.ok, "{:?}", report.problems);
        assert_eq!(report.tc_count, 2);

        std::fs::create_dir_all(ws.report_dir()).unwrap();
        std::fs::write(ws.review_path(1), "# 检查\nCHECK: PASS\n").unwrap();
        let check = ws.review_tests_check(1);
        assert!(check.required && !check.ok && !check.has_table);

        std::fs::write(
            ws.review_path(1),
            "# 检查\n\n## 测试用例执行\n\n| TC-1 | AC-1 | 通过 | 截图 |\n\nCHECK: PASS\n",
        )
        .unwrap();
        let check = ws.review_tests_check(1);
        assert!(!check.ok);
        assert_eq!(check.missing_tcs, vec!["TC-2".to_string()]);

        std::fs::write(
            ws.review_path(1),
            "# 检查\n\n## 测试用例执行\n\n| TC-1 | AC-1 | 通过 | 截图 |\n| TC-2 | AC-2 | 通过 | 截图 |\n\nCHECK: PASS\n",
        )
        .unwrap();
        let check = ws.review_tests_check(1);
        assert!(check.ok, "{:?}", check.missing_tcs);
        let _ = std::fs::remove_dir_all(&base);
    }

    /// 没有 `ACCEPTANCE.md` 时，用例写「对应：任务书验收 1」也必须算合格：
    /// 这类任务拿不到 `AC-n` 编号，硬要求会让用例永远校验不过、测试阶段直接停。
    #[test]
    fn test_cases_accept_non_ac_mapping_without_acceptance_doc() {
        let base =
            std::env::temp_dir().join(format!("ai-team-tests-mapping-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&base);
        std::fs::create_dir_all(&base).unwrap();
        let ws = TaskWorkspace {
            task_id: "task-1".to_string(),
            root: base.join(META_DIR).join("task-1"),
            work_dir: Some(base.clone()),
            workspace_id: None,
        };
        std::fs::create_dir_all(ws.docs_dir()).unwrap();
        std::fs::write(
            ws.tests_path(),
            "# 测试用例\n\n- TC-1：GET /ping 返回 pong\n  对应：任务书验收 1（/ping 输出 pong）\n  步骤：curl /ping\n  预期：pong\n\n- TC-2：未知路径 404\n  对应：任务书验收 2\n  预期：404\n",
        )
        .unwrap();
        let report = ws.validate_tests();
        assert!(report.ok, "{:?}", report.problems);
        assert_eq!(report.tc_count, 2);

        // 完全没写「对应」仍然不合格。
        std::fs::write(
            ws.tests_path(),
            "# 测试用例\n\n- TC-1：随便写点\n  步骤：跑一下\n",
        )
        .unwrap();
        let report = ws.validate_tests();
        assert!(!report.ok);
        assert!(report.problems.iter().any(|p| p.contains("对应")));
        let _ = std::fs::remove_dir_all(&base);
    }

    /// 回归：PM 常把用例写成 Markdown 三级标题（`### TC-1：…`）。
    /// 只认 `- TC-n：` 会把一份格式正常的用例判成「没有任何用例」，测试阶段直接停。
    #[test]
    fn test_cases_accept_markdown_headings() {
        let base =
            std::env::temp_dir().join(format!("ai-team-tests-heading-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&base);
        std::fs::create_dir_all(&base).unwrap();
        let ws = TaskWorkspace {
            task_id: "task-1".to_string(),
            root: base.join(META_DIR).join("task-1"),
            work_dir: Some(base.clone()),
            workspace_id: None,
        };
        std::fs::create_dir_all(ws.docs_dir()).unwrap();
        std::fs::write(
            ws.tests_path(),
            "# 用例\n\n### TC-1：添加任务\n- 对应：任务书验收 1\n- 步骤：输入并点添加\n- 预期：列表出现\n\n### TC-2：删除任务\n- 对应：任务书验收 2\n- 预期：列表为空\n",
        )
        .unwrap();
        let report = ws.validate_tests();
        assert!(report.ok, "{:?}", report.problems);
        assert_eq!(report.tc_count, 2);
        assert_eq!(ws.parse_test_cases()[1].id, "TC-2");
        let _ = std::fs::remove_dir_all(&base);
    }

    /// 回归：`recent_timeline` 只返回框架事件的原始行；旧时间线里的角色动作行与
    /// 多行详情续行（含以 `- ` 开头的中文/英文列表项）不能混进给 PM 的上下文。
    #[test]
    fn recent_timeline_keeps_only_framework_event_lines() {
        let base = std::env::temp_dir().join(format!("ai-team-recent-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&base);
        let ws = TaskWorkspace::create(&base, Some("test")).unwrap();
        std::fs::write(
            ws.timeline_path(),
            "\
# 任务时间线

- 2026-12-18 12:00:00 [调度器] 会话已创建
- 2026-12-18 12:00:01 [pm] 思考过程 ⟪Let me think.
- 中文列表项：很长很长的一条续行，旧解析器会在这里 panic
- English bullet continuation line
Let me write it.⟫
- 2026-12-18 12:00:02 [dev] 调用工具：读取 README.md

## 阶段 2/3：开发实现

- 2026-12-18 12:00:03 [调度器] 开发会话 ID 已记录：dev-1
",
        )
        .unwrap();
        let recent = ws.recent_timeline(2);
        assert_eq!(
            recent,
            "## 阶段 2/3：开发实现\n- 2026-12-18 12:00:03 [调度器] 开发会话 ID 已记录：dev-1"
        );
        assert!(!recent.contains("思考过程"));
        assert!(!recent.contains("中文列表项"));
        assert!(!recent.contains("[pm]"));
        assert!(!recent.contains("[dev]"));

        // 缺失 timeline 时保持原有兜底文案。
        let empty = TaskWorkspace::create(&base, Some("empty")).unwrap();
        assert_eq!(empty.recent_timeline(5), "暂无进度记录。");
        let _ = std::fs::remove_dir_all(&base);
    }
}
