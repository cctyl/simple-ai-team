//! 任务级后台进程：由框架自己拉起，完全脱离 agent 的进程树。
//!
//! agent（PM / 开发）是**短命子进程**：它自己用 shell 起的服务活不过本轮。
//! CLI 的沙箱会拦截 `start` / `Start-Process` / WMI 这类「创建分离进程」的动作；
//! 就算用普通方式起来了，也还在 agent 的进程树里，agent 退出或调度器 30 秒判定
//! 到期时会被 `taskkill /T` 一起清掉。
//!
//! 所以长跑进程（dev server、预览服务、数据库）交给这里：
//! - 由框架直接 spawn，Windows 上带 `CREATE_NO_WINDOW`，不在 agent 的树里；
//! - stdout / stderr 追加写入 `<项目>/.ai-team/runtime/<name>.log`，不占用任何管道；
//! - PID、命令行、退出码落 `<项目>/.ai-team/runtime/processes.json`——**台账按项目共享**，
//!   同一项目的任何会话都能查、能停，网页遥测面板看到的也是整个工作区
//!   （只滤掉已退出的）；记录里额外带一条 `taskId`（谁拉的），只在删会话时
//!   用来认领自己拉起的那些进程，不参与展示筛选；
//! - 启动前清掉框架自身的 `PORT`，不让项目进程被框架的端口带偏。
//!
//! 注意：**不要**在 `cmd /C` 外面套 `DETACHED_PROCESS`。实测（Windows 11）
//! `cmd /C` + `DETACHED_PROCESS` 时 cmd 会丢掉子进程的 stdout，日志恒为 0 字节；
//! 换成 `CREATE_NO_WINDOW` 后日志正常，且同样不弹窗、Ctrl+C 不波及。

use crate::workspace::{TaskWorkspace, canonical_dir, display_path};
use anyhow::{Context, Result, bail};
use serde::{Deserialize, Serialize};
use std::io::Write;
use std::path::PathBuf;
use std::process::{Command, Stdio};

/// 进程表的读写锁：同名进程只能有一个，避免两个请求同时通过检查。
static REGISTRY_LOCK: std::sync::Mutex<()> = std::sync::Mutex::new(());

/// 一条后台进程记录（落盘到 `runtime/processes.json`）。
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ProcessRecord {
    pub name: String,
    pub command: String,
    pub cwd: String,
    pub pid: u32,
    /// 日志文件，相对任务根目录（如 `runtime/dev-server.log`）。
    pub log: String,
    pub started_at: String,
    #[serde(default)]
    pub stopped_at: Option<String>,
    /// 进程自己退出时的退出码。为 `None` 表示还没退出过（或被框架停掉后没拿到）。
    #[serde(default)]
    pub exit_code: Option<i32>,
    /// 界面展示用的端口：agent 调接口时顺带传入，框架**不用它**启动进程，
    /// 真实端口以进程日志为准。没有就是 `None`。
    #[serde(default)]
    pub port: Option<u16>,
    /// 拉起这个进程的会话 ID。旧台账没有该字段；删会话时按它认领要清理的进程。
    #[serde(default)]
    pub task_id: Option<String>,
}

/// 列表视图：多一个「现在还活着吗」的判断。
#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct ProcessView {
    #[serde(flatten)]
    pub record: ProcessRecord,
    pub running: bool,
    /// 已经活了多久（秒）。刚起来就退出时这个数会很小，一眼能看出来。
    pub alive_seconds: u64,
    /// 日志文件绝对路径，agent 直接读它确认端口有没有起来。
    pub log_path: String,
}

#[derive(Debug, Default, Serialize, Deserialize)]
struct Registry {
    #[serde(default)]
    processes: Vec<ProcessRecord>,
}

fn runtime_dir(ws: &TaskWorkspace) -> PathBuf {
    ws.project_runtime_dir()
}

/// 记录里相对路径（`runtime/<name>.log`）的绝对化：相对项目元数据目录。
fn log_abs(ws: &TaskWorkspace, rel: &str) -> PathBuf {
    ws.project_meta_dir().join(rel)
}

fn registry_path(ws: &TaskWorkspace) -> PathBuf {
    runtime_dir(ws).join("processes.json")
}

fn load(ws: &TaskWorkspace) -> Result<Registry> {
    let path = registry_path(ws);
    if !path.is_file() {
        return Ok(Registry::default());
    }
    let raw = std::fs::read_to_string(&path)
        .with_context(|| format!("读取进程表失败：{}", path.display()))?;
    if raw.trim().is_empty() {
        return Ok(Registry::default());
    }
    serde_json::from_str(&raw).with_context(|| format!("解析进程表失败：{}", path.display()))
}

fn save(ws: &TaskWorkspace, registry: &Registry) -> Result<()> {
    let dir = runtime_dir(ws);
    std::fs::create_dir_all(&dir)
        .with_context(|| format!("创建 runtime 目录失败：{}", dir.display()))?;
    let path = registry_path(ws);
    let text = serde_json::to_string_pretty(registry).context("序列化进程表失败")?;
    let tmp = path.with_extension("json.tmp");
    std::fs::write(&tmp, text).with_context(|| format!("写入临时进程表失败：{}", tmp.display()))?;
    if path.exists() {
        std::fs::remove_file(&path)
            .with_context(|| format!("覆盖旧进程表失败：{}", path.display()))?;
    }
    std::fs::rename(&tmp, &path).with_context(|| format!("落盘进程表失败：{}", path.display()))?;
    Ok(())
}

/// 拉起一个后台进程。`name` 为空时从命令里猜一个；`cwd` 为空时用项目代码目录。
///
/// `task_id` 记下是哪个会话拉的（删会话时用它认领要停的进程）；`port` 只是给界面看的
/// 预期端口，不参与启动。两者都可缺省。
pub fn start(
    ws: &TaskWorkspace,
    cmd: &str,
    name: &str,
    cwd: &str,
    task_id: Option<&str>,
    port: Option<u16>,
) -> Result<ProcessRecord> {
    let _guard = REGISTRY_LOCK.lock().unwrap_or_else(|e| e.into_inner());
    let command = cmd.trim().to_string();
    if command.is_empty() {
        bail!("cmd 不能为空：请给出完整命令行，例如 `npm run dev`");
    }
    if command.chars().count() > 2000 {
        bail!("cmd 过长（上限 2000 字符）");
    }
    let name = process_name(name, &command)?;
    let mut registry = load(ws)?;
    if let Some(existing) = registry.processes.iter().find(|p| p.name == name) {
        if existing.stopped_at.is_none() && process_alive(existing.pid) {
            bail!(
                "同名进程 `{name}` 已在运行（PID {}），要重启请先调 stop",
                existing.pid
            );
        }
    }

    let work = resolve_cwd(ws, cwd)?;
    let dir = runtime_dir(ws);
    std::fs::create_dir_all(&dir)
        .with_context(|| format!("创建 runtime 目录失败：{}", dir.display()))?;
    let log_abs = dir.join(format!("{name}.log"));
    let mut file = std::fs::OpenOptions::new()
        .create(true)
        .append(true)
        .open(&log_abs)
        .with_context(|| format!("打开日志文件失败：{}", log_abs.display()))?;
    let _ = writeln!(
        file,
        "\n===== {} 启动：{}（cwd={}）=====",
        crate::state::timestamp(),
        command,
        display_path(&work)
    );
    let _ = file.flush();

    let stdout = file
        .try_clone()
        .with_context(|| format!("复制日志句柄失败：{}", log_abs.display()))?;
    let stderr = file
        .try_clone()
        .with_context(|| format!("复制日志句柄失败：{}", log_abs.display()))?;

    let mut builder = shell_command(&command);
    // 框架自己的部署变量不该传染给用户项目：`PORT` 是最典型的一个
    // （`restart-backend.bat` 曾把框架端口写进 PORT，导致项目进程绑到框架的端口上）。
    // 要指定端口就在 cmd 里显式写 `set PORT=8082&&...`，那样也会留在日志抬头里。
    builder
        .env_remove("PORT")
        .current_dir(&work)
        .stdin(Stdio::null())
        .stdout(stdout)
        .stderr(stderr);
    let mut child = builder
        .spawn()
        .with_context(|| format!("启动后台进程失败：{command}"))?;
    let pid = child.id();

    let record = ProcessRecord {
        name: name.clone(),
        command,
        cwd: display_path(&work),
        pid,
        log: format!("runtime/{name}.log"),
        started_at: crate::state::timestamp(),
        stopped_at: None,
        exit_code: None,
        port,
        task_id: task_id
            .map(str::trim)
            .filter(|id| !id.is_empty())
            .map(str::to_string),
    };
    registry.processes.retain(|p| p.name != name);
    registry.processes.push(record.clone());
    save(ws, &registry)?;

    // 先把台账落盘，再开守候线程，避免进程秒退时读不到记录。
    // `wait()` 只是等它结束，不会杀进程，也不影响它独立运行。
    let watch_ws = ws.clone();
    let watch_name = name.clone();
    std::thread::spawn(move || {
        let code = child.wait().ok().and_then(|status| status.code());
        record_exit(&watch_ws, &watch_name, pid, code);
    });
    Ok(record)
}

/// 守候线程在进程退出后调用：日志追加一行退出码，台账同步。
/// agent 看这一行就能分清「还活着但没输出」和「起来就崩了」。
fn record_exit(ws: &TaskWorkspace, name: &str, pid: u32, code: Option<i32>) {
    let log_abs = runtime_dir(ws).join(format!("{name}.log"));
    if let Ok(mut file) = std::fs::OpenOptions::new()
        .create(true)
        .append(true)
        .open(&log_abs)
    {
        let _ = writeln!(
            file,
            "===== {} 进程退出（PID {}，退出码 {}）=====",
            crate::state::timestamp(),
            pid,
            code.map(|c| c.to_string())
                .unwrap_or_else(|| "未知".to_string())
        );
        let _ = file.flush();
    }

    let _guard = REGISTRY_LOCK.lock().unwrap_or_else(|e| e.into_inner());
    let Ok(mut registry) = load(ws) else {
        return;
    };
    let mut changed = false;
    for record in registry.processes.iter_mut() {
        if record.pid == pid && record.name == name && record.exit_code.is_none() {
            record.exit_code = Some(code.unwrap_or(-1));
            changed = true;
        }
    }
    if changed {
        let _ = save(ws, &registry);
    }
}

/// 停止一个（`name` 非空）或全部（`name` 为空）后台进程，返回真正被停掉的名字。
pub fn stop(ws: &TaskWorkspace, name: &str) -> Result<Vec<String>> {
    let _guard = REGISTRY_LOCK.lock().unwrap_or_else(|e| e.into_inner());
    let target = name.trim();
    let mut registry = load(ws)?;
    if registry.processes.is_empty() {
        return Ok(Vec::new());
    }
    if !target.is_empty() && !registry.processes.iter().any(|p| p.name == target) {
        bail!("没有名为 `{target}` 的后台进程");
    }
    let mut stopped = Vec::new();
    for record in registry.processes.iter_mut() {
        if !target.is_empty() && record.name != target {
            continue;
        }
        if record.stopped_at.is_none() && process_alive(record.pid) {
            kill_tree(record.pid);
            stopped.push(record.name.clone());
        }
        if record.stopped_at.is_none() {
            record.stopped_at = Some(crate::state::timestamp());
        }
    }
    if !target.is_empty() && stopped.is_empty() {
        bail!("`{target}` 已经不在运行");
    }
    save(ws, &registry)?;
    Ok(stopped)
}

/// 列出全部后台进程，并标出此刻是否还活着。
pub fn list(ws: &TaskWorkspace) -> Result<Vec<ProcessView>> {
    let registry = load(ws)?;
    Ok(registry
        .processes
        .iter()
        .map(|record| ProcessView {
            running: record.exit_code.is_none()
                && record.stopped_at.is_none()
                && process_alive(record.pid),
            alive_seconds: alive_seconds(&record.started_at),
            log_path: display_path(&log_abs(ws, &record.log)),
            record: record.clone(),
        })
        .collect())
}

/// 界面遥测面板的列表：整个工作区里还在跑的进程，不区分是谁拉起的。
///
/// 只返回还活着的：已退出的记录留在台账里给 agent 判断崩溃原因，但对面板用户来说
/// 既不能点也不能停，堆在卡片上只会把正在跑的服务挤出视野。
pub fn list_running(ws: &TaskWorkspace) -> Result<Vec<ProcessView>> {
    let mut views = list(ws)?;
    views.retain(|view| view.running);
    Ok(views)
}

/// 界面停止键：同一工作区里谁都能停，只拒绝空名字（那等于停掉整个工作区的进程）。
pub fn stop_from_panel(ws: &TaskWorkspace, name: &str) -> Result<Vec<String>> {
    let target_name = name.trim();
    if target_name.is_empty() {
        bail!("name 不能为空：请指明要停哪个进程");
    }
    stop(ws, target_name)
}

/// 停掉某个会话拉起的全部进程（删会话时用）。
///
/// 台账按工作区共享，所以这里**不能**用 `stop(ws, "")`——那会把同工作区其它会话
/// 正在用的服务一起杀掉。只按 `task_id` 认领自己拉起的那些。
pub fn stop_for_owner(ws: &TaskWorkspace, task_id: &str) -> Result<Vec<String>> {
    let owner = task_id.trim();
    if owner.is_empty() {
        return Ok(Vec::new());
    }
    // 先只读地收集名字：`stop` 自己会拿 REGISTRY_LOCK，持锁再调会死锁。
    let names: Vec<String> = load(ws)?
        .processes
        .iter()
        .filter(|record| record.task_id.as_deref() == Some(owner))
        .filter(|record| record.stopped_at.is_none() && process_alive(record.pid))
        .map(|record| record.name.clone())
        .collect();
    let mut stopped = Vec::new();
    for name in names {
        if let Ok(hit) = stop(ws, &name) {
            stopped.extend(hit);
        }
    }
    Ok(stopped)
}

fn alive_seconds(started_at: &str) -> u64 {
    chrono::NaiveDateTime::parse_from_str(started_at, "%Y-%m-%d %H:%M:%S")
        .map(|started| {
            (chrono::Local::now().naive_local() - started)
                .num_seconds()
                .max(0) as u64
        })
        .unwrap_or(0)
}

/// 进程名：允许字母数字、`-`、`_`、`.`，长度 1~40；为空时从命令首词推导。
fn process_name(raw: &str, command: &str) -> Result<String> {
    let trimmed = raw.trim();
    let candidate = if trimmed.is_empty() {
        guess_name(command)
    } else {
        trimmed.to_string()
    };
    if candidate.is_empty() {
        bail!("name 不能为空，且无法从 cmd 推导（请显式传 name，如 dev-server）");
    }
    if candidate.chars().count() > 40 {
        bail!("name 过长（上限 40 字符）");
    }
    if !candidate
        .chars()
        .all(|c| c.is_ascii_alphanumeric() || matches!(c, '-' | '_' | '.'))
    {
        bail!("name 只能包含字母、数字、`-`、`_`、`.`：{candidate}");
    }
    if candidate.starts_with('.') {
        bail!("name 不能以 `.` 开头：{candidate}");
    }
    Ok(candidate)
}

/// 从命令行首词猜名字：`npm run dev` -> `npm`，`.../simple-backup.exe` -> `simple-backup`。
fn guess_name(command: &str) -> String {
    let first = command.split_whitespace().next().unwrap_or("");
    let stem = first
        .rsplit(|c| c == '/' || c == '\\')
        .next()
        .unwrap_or("")
        .trim_matches('"')
        .trim_matches('\'');
    let stem = stem.rsplit_once('.').map(|(head, _)| head).unwrap_or(stem);
    stem.chars()
        .filter(|c| c.is_ascii_alphanumeric() || matches!(c, '-' | '_' | '.'))
        .take(40)
        .collect()
}

/// 工作目录：缺省用项目代码目录；显式指定时必须落在项目目录内。
fn resolve_cwd(ws: &TaskWorkspace, cwd: &str) -> Result<PathBuf> {
    let code_dir = ws.code_dir();
    let base = canonical_dir(&display_path(&code_dir))
        .with_context(|| format!("项目代码目录不存在或不可访问：{}", display_path(&code_dir)))?;
    let raw = cwd.trim();
    if raw.is_empty() {
        return Ok(base);
    }
    let requested = canonical_dir(raw)?;
    if !requested.starts_with(&base) {
        bail!(
            "cwd 必须位于项目目录内：{}（项目目录 {}）",
            display_path(&requested),
            display_path(&base)
        );
    }
    Ok(requested)
}

/// 用系统 shell 包一层：`cmd /C`（Windows）/`sh -c`（其他平台）。
#[cfg(windows)]
fn shell_command(line: &str) -> Command {
    use std::os::windows::process::CommandExt;
    // CREATE_NO_WINDOW：不弹控制台窗口，Ctrl+C 也不会顺带打到它。
    // 这里**不能**用 DETACHED_PROCESS：`cmd /C` 在 DETACHED 下会丢掉子进程的
    // stdout，日志永远是 0 字节（实测），agent 就再也判断不出启动结果。
    // CREATE_NEW_PROCESS_GROUP：独立进程组，停止时能整组结束。
    const CREATE_NO_WINDOW: u32 = 0x0800_0000;
    const CREATE_NEW_PROCESS_GROUP: u32 = 0x0000_0200;
    let mut cmd = Command::new("cmd.exe");
    cmd.arg("/C")
        .arg(line)
        .creation_flags(CREATE_NO_WINDOW | CREATE_NEW_PROCESS_GROUP);
    cmd
}

#[cfg(not(windows))]
fn shell_command(line: &str) -> Command {
    let mut cmd = Command::new("sh");
    cmd.arg("-c").arg(line);
    cmd
}

/// 进程是否还在运行。查不到就当作活着（宁可让用户看到「在运行」，也不要误报已退出）。
#[cfg(windows)]
fn process_alive(pid: u32) -> bool {
    use std::os::windows::process::CommandExt;
    const CREATE_NO_WINDOW: u32 = 0x0800_0000;
    let out = Command::new("tasklist")
        .args(["/FI", &format!("PID eq {pid}"), "/FO", "CSV", "/NH"])
        .creation_flags(CREATE_NO_WINDOW)
        .output();
    match out {
        Ok(output) => String::from_utf8_lossy(&output.stdout).contains(&pid.to_string()),
        Err(_) => true,
    }
}

#[cfg(not(windows))]
fn process_alive(pid: u32) -> bool {
    Command::new("kill")
        .arg("-0")
        .arg(pid.to_string())
        .status()
        .map(|s| s.success())
        .unwrap_or(true)
}

/// 结束整个进程组：服务通常会再 fork 子进程（node worker、dotnet host 等）。
#[cfg(windows)]
fn kill_tree(pid: u32) {
    use std::os::windows::process::CommandExt;
    const CREATE_NO_WINDOW: u32 = 0x0800_0000;
    let _ = Command::new("taskkill")
        .args(["/PID", &pid.to_string(), "/T", "/F"])
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .creation_flags(CREATE_NO_WINDOW)
        .status();
}

#[cfg(not(windows))]
fn kill_tree(pid: u32) {
    let _ = Command::new("kill")
        .arg("-TERM")
        .arg(pid.to_string())
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .status();
    std::thread::sleep(std::time::Duration::from_millis(300));
    if process_alive(pid) {
        let _ = Command::new("kill")
            .arg("-KILL")
            .arg(pid.to_string())
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .status();
    }
}

/// 日志文件的绝对路径（供调用方拼接提示）。
pub fn log_display(ws: &TaskWorkspace, name: &str) -> String {
    display_path(&runtime_dir(ws).join(format!("{name}.log")))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn process_name_accepts_safe_names() {
        assert_eq!(
            process_name("dev-server", "npm run dev").unwrap(),
            "dev-server"
        );
        assert_eq!(process_name("  web_1.0 ", "x").unwrap(), "web_1.0");
    }

    #[test]
    fn process_name_guesses_from_command() {
        assert_eq!(process_name("", "npm run dev").unwrap(), "npm");
        assert_eq!(
            process_name(
                "",
                "\"F:/Project/app/server/target/debug/simple-backup.exe\" --port 18080"
            )
            .unwrap(),
            "simple-backup"
        );
    }

    /// 真起一个长跑进程：能查到、有日志、能停掉。这是这套托管唯一的硬承诺。
    #[cfg(windows)]
    const LONG_RUNNING: &str = "ping -n 30 127.0.0.1";
    #[cfg(not(windows))]
    const LONG_RUNNING: &str = "sleep 30";

    #[test]
    fn start_list_and_stop_roundtrip() {
        let base = std::env::temp_dir().join(format!("ai-team-procs-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&base);
        std::fs::create_dir_all(&base).unwrap();
        let ws = TaskWorkspace::create_in(&base, 1, None, None).unwrap();

        let record = start(&ws, LONG_RUNNING, "sleeper", "", Some("task-a"), Some(5173)).unwrap();
        assert_eq!(record.name, "sleeper");
        assert_eq!(record.port, Some(5173), "展示端口应当落进台账");
        assert_eq!(record.task_id.as_deref(), Some("task-a"));
        assert!(record.pid > 0, "应当拿到 PID");
        assert!(process_alive(record.pid), "刚拉起的进程应当是活的");
        assert!(log_abs(&ws, &record.log).is_file(), "日志文件应当已创建");

        // 同名重复启动必须被拒绝，避免端口被占两次。
        assert!(start(&ws, LONG_RUNNING, "sleeper", "", None, None).is_err());

        let views = list(&ws).unwrap();
        assert!(
            views
                .iter()
                .any(|p| p.record.name == "sleeper" && p.running)
        );

        // 进程属于工作区不属于会话：A 会话拉的进程，切到 B 会话的界面也要看得到，
        // 列表不带任何会话参数，拿到的就是整个工作区。
        assert!(
            list_running(&ws)
                .unwrap()
                .iter()
                .any(|p| p.record.name == "sleeper"),
            "同一工作区的另一个会话必须能看到这些进程"
        );
        // 同一工作区里谁都能停；空名字等于停掉整个工作区的进程，面板不给这个口子。
        assert!(stop_from_panel(&ws, "").is_err());

        let stopped = stop_from_panel(&ws, "sleeper").unwrap();
        assert_eq!(stopped, vec!["sleeper".to_string()]);
        std::thread::sleep(std::time::Duration::from_millis(800));
        assert!(!process_alive(record.pid), "停止后进程不应还活着");

        let _ = std::fs::remove_dir_all(&base);
    }

    /// 面板只关心活着的东西：已经退出的记录不该占着卡片，但 agent 侧台账仍要看得到。
    #[test]
    fn exited_process_hidden_from_panel_list() {
        let base =
            std::env::temp_dir().join(format!("ai-team-procs-hidden-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&base);
        std::fs::create_dir_all(&base).unwrap();
        let ws = TaskWorkspace::create_in(&base, 1, None, None).unwrap();

        let record = start(&ws, "echo done", "oneshot", "", Some("task-a"), None).unwrap();
        assert!(record.pid > 0);

        let mut exited = false;
        for _ in 0..60 {
            std::thread::sleep(std::time::Duration::from_millis(50));
            if list(&ws)
                .unwrap()
                .iter()
                .any(|p| p.record.name == "oneshot" && p.record.exit_code.is_some())
            {
                exited = true;
                break;
            }
        }
        assert!(exited, "进程应当已经退出并记下退出码");

        assert!(
            !list_running(&ws)
                .unwrap()
                .iter()
                .any(|p| p.record.name == "oneshot"),
            "已退出的进程不该出现在面板列表里"
        );
        assert!(
            list(&ws)
                .unwrap()
                .iter()
                .any(|p| p.record.name == "oneshot"),
            "agent 侧台账仍要保留退出记录，用来判断是崩了还是没输出"
        );

        let _ = std::fs::remove_dir_all(&base);
    }

    /// 台账按工作区共享后，删一个会话不能连带杀掉别的会话正在用的服务。
    #[test]
    fn deleting_session_does_not_kill_other_sessions_processes() {
        let base =
            std::env::temp_dir().join(format!("ai-team-procs-delete-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&base);
        std::fs::create_dir_all(&base).unwrap();
        let ws = TaskWorkspace::create_in(&base, 1, None, None).unwrap();

        let mine = start(&ws, LONG_RUNNING, "sleeper-a", "", Some("task-a"), None).unwrap();
        let other = start(&ws, LONG_RUNNING, "sleeper-b", "", Some("task-b"), None).unwrap();

        // 删会话时执行的清理动作：只认自己拉起的那些。
        let stopped = stop_for_owner(&ws, "task-a").unwrap();
        assert_eq!(stopped, vec!["sleeper-a".to_string()]);

        std::thread::sleep(std::time::Duration::from_millis(800));
        assert!(!process_alive(mine.pid), "本会话拉起的进程要停掉");
        assert!(
            process_alive(other.pid),
            "同工作区其它会话正在用的进程不能被连带杀掉"
        );

        let _ = stop(&ws, "");
        let _ = std::fs::remove_dir_all(&base);
    }

    /// 进程退出后要能拿到退出码；框架的 `PORT` 不能传给项目进程。
    #[test]
    fn exit_code_recorded_and_port_not_inherited() {
        let base = std::env::temp_dir().join(format!("ai-team-procs-exit-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&base);
        std::fs::create_dir_all(&base).unwrap();
        let ws = TaskWorkspace::create_in(&base, 1, None, None).unwrap();

        // 不安全的进程级环境变量：只在本用例里临时设置，结束时清掉。
        unsafe { std::env::set_var("PORT", "8787") };
        let record = start(&ws, "echo PORT=[%PORT%]", "echo-port", "", None, None).unwrap();
        assert_eq!(record.exit_code, None);

        let mut exit_code = None;
        for _ in 0..60 {
            std::thread::sleep(std::time::Duration::from_millis(50));
            let views = list(&ws).unwrap();
            if let Some(view) = views.iter().find(|p| p.record.name == "echo-port") {
                if view.record.exit_code.is_some() {
                    exit_code = view.record.exit_code;
                    assert!(!view.running, "已退出的进程不能显示 running");
                    break;
                }
            }
        }
        unsafe { std::env::remove_var("PORT") };
        assert_eq!(exit_code, Some(0), "应当记录到退出码 0");

        let log = std::fs::read_to_string(log_abs(&ws, "runtime/echo-port.log")).unwrap();
        assert!(
            log.lines().any(|line| line.trim() == "PORT=[%PORT%]"),
            "PORT 不该被继承（cmd 会原样保留 %PORT%）：{log}"
        );
        assert!(log.contains("进程退出"), "日志要写明退出码：{log}");

        let _ = std::fs::remove_dir_all(&base);
    }

    #[test]
    fn process_name_rejects_escaping_names() {
        assert!(process_name("../evil", "x").is_err());
        assert!(process_name("a b", "x").is_err());
        assert!(process_name(".hidden", "x").is_err());
        assert!(process_name("", "&&&").is_err());
    }

    /// 旧版台账没有 `port` / `taskId`：必须能读；进程早就不在了，面板上自然也不显示。
    #[test]
    fn legacy_registry_without_new_fields_still_loads() {
        let base =
            std::env::temp_dir().join(format!("ai-team-procs-legacy-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&base);
        std::fs::create_dir_all(&base).unwrap();
        let ws = TaskWorkspace::create_in(&base, 1, None, None).unwrap();

        let legacy = r#"{"processes":[{"name":"old","command":"npm run dev","cwd":"D:/p","pid":999999,"log":"runtime/old.log","startedAt":"2025-01-01 00:00:00"}]}"#;
        let dir = runtime_dir(&ws);
        std::fs::create_dir_all(&dir).unwrap();
        std::fs::write(dir.join("processes.json"), legacy).unwrap();

        let registry = load(&ws).unwrap();
        assert_eq!(registry.processes.len(), 1);
        assert_eq!(registry.processes[0].port, None);
        assert_eq!(registry.processes[0].task_id, None);
        assert!(list_running(&ws).unwrap().is_empty());
        assert!(stop_from_panel(&ws, "old").is_err());

        let _ = std::fs::remove_dir_all(&base);
    }
}
