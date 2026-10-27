//! ai-team：AI 团队调度器。

mod agent;
mod chat;
mod cli;
mod config;
mod doctor;
mod git;
mod models;
mod opener;
mod orchestrator;
mod prompts;
mod protocol;
mod server;
mod state;
mod store;
mod timeline;
mod workspace;

use anyhow::{Context, Result, bail};
use clap::Parser;
use cli::{Cli, Command};
use config::LoadedConfig;
use state::{StageStatus, TaskState};
use std::path::{Path, PathBuf};
use workspace::TaskWorkspace;

#[tokio::main]
async fn main() {
    let cli = Cli::parse();
    match dispatch(cli).await {
        Ok(code) => {
            if code != 0 {
                std::process::exit(code);
            }
        }
        Err(err) => {
            eprintln!("\n[错误] {err:#}");
            std::process::exit(1);
        }
    }
}

async fn dispatch(cli: Cli) -> Result<i32> {
    let loaded = LoadedConfig::load(&cli.config)?;
    // 旧布局（workspace/<task-id>/code）的任务根目录，保留用于历史任务。
    let legacy_root = loaded.workspace_root(cli.workspace.as_deref());

    match cli.command {
        Command::Run(args) => {
            let requirement = read_requirement(&args)?;
            let work_dir = resolve_work_dir(args.dir.as_deref())?;
            let record = loaded.store.upsert_workspace(
                &workspace::display_path(&work_dir),
                &dir_name(&work_dir),
            )?;
            let seq = store::workspace_seq(&record.id);
            let ws = TaskWorkspace::create_in(&work_dir, seq, Some(&record.id), None)?;
            let task_dir = ws.root.clone();
            let state = orchestrator::run(
                &loaded,
                ws,
                requirement,
                args.title,
                args.max_reject,
                args.simulate_reject.unwrap_or(0),
            )
            .await?;
            report_outcome(&state, &task_dir)
        }
        Command::Doctor(args) => {
            let target = match args.dir {
                Some(dir) => Some(resolve_work_dir(Some(&dir))?),
                None => None,
            };
            let ok = doctor::run(&loaded, &legacy_root, target.as_deref()).await?;
            Ok(if ok { 0 } else { 2 })
        }
        Command::List => {
            list_tasks(&loaded, &legacy_root)?;
            Ok(0)
        }
        Command::Show(args) => {
            show_task(&loaded, &legacy_root, args.task.as_deref(), args.tail)?;
            Ok(0)
        }
        Command::Serve(args) => {
            server::serve(loaded, legacy_root, args.port, args.static_dir).await?;
            Ok(0)
        }
    }
}

/// 目标项目目录：相对路径按当前目录解析，不存在就创建，最后取规范绝对路径。
fn resolve_work_dir(dir: Option<&Path>) -> Result<PathBuf> {
    let raw = match dir {
        Some(path) => path.to_path_buf(),
        None => std::env::current_dir().context("读取当前目录失败")?,
    };
    let abs = if raw.is_absolute() {
        raw
    } else {
        std::env::current_dir()
            .context("读取当前目录失败")?
            .join(raw)
    };
    std::fs::create_dir_all(&abs)
        .with_context(|| format!("无法创建或访问工作目录：{}", abs.display()))?;
    let canonical = std::fs::canonicalize(&abs)
        .with_context(|| format!("无法解析工作目录：{}", abs.display()))?;
    if !canonical.is_dir() {
        bail!("不是目录：{}", abs.display());
    }
    Ok(canonical)
}

fn dir_name(path: &Path) -> String {
    path.file_name()
        .map(|name| name.to_string_lossy().to_string())
        .filter(|name| !name.trim().is_empty())
        .unwrap_or_else(|| workspace::display_path(path))
}

fn report_outcome(state: &TaskState, task_dir: &Path) -> Result<i32> {
    let docs_dir = if task_dir.join("docs/iterations/REQ-001").is_dir() {
        "docs/iterations/REQ-001"
    } else {
        "docs"
    };
    let work_dir = state
        .work_dir
        .clone()
        .unwrap_or_else(|| task_dir.join("code").display().to_string());

    match state.status {
        StageStatus::Delivered => {
            println!(
                "\n[完成] 任务 {} 已交付，请按 {docs_dir}/ACCEPTANCE.md 验收。",
                state.task_id
            );
            println!("       会话数据：{}", task_dir.display());
            println!("       代码目录：{work_dir}");
            Ok(0)
        }
        StageStatus::Paused => {
            println!(
                "\n[已暂停] 任务 {} 停在「已暂停」，需要人工介入。",
                state.task_id
            );
            if let Some(reason) = &state.last_error {
                println!("       原因：{reason}");
            }
            println!("       会话数据：{}", task_dir.display());
            println!("       代码目录：{work_dir}");
            println!("       查看详情：ai-team show {}", state.task_id);
            Ok(3)
        }
        other => {
            bail!("任务停在未预期状态：{}", other.label());
        }
    }
}

fn read_requirement(args: &cli::RunArgs) -> Result<String> {
    if let Some(text) = &args.requirement {
        if text.trim().is_empty() {
            bail!("--requirement 的内容为空");
        }
        return Ok(text.clone());
    }

    if let Some(path) = &args.requirement_file {
        let text = std::fs::read_to_string(path)
            .with_context(|| format!("读取需求文件失败：{}", path.display()))?;
        if text.trim().is_empty() {
            bail!("需求文件内容为空：{}", path.display());
        }
        return Ok(text);
    }

    eprintln!("请粘贴需求内容，结束后按 Ctrl+Z 再回车（Windows）/ Ctrl+D（Unix）：");
    use std::io::Read;
    let mut buffer = String::new();
    std::io::stdin()
        .read_to_string(&mut buffer)
        .context("读取标准输入失败")?;
    if buffer.trim().is_empty() {
        bail!(
            "没有收到需求内容。用法：ai-team run --requirement \"...\" 或 ai-team run --requirement-file 需求.md"
        );
    }
    Ok(buffer)
}

/// 所有可见会话（跨工作区），按更新时间倒序；软删除的会话不列出。
fn collect_tasks(loaded: &LoadedConfig, legacy_root: &Path) -> Vec<(String, TaskWorkspace, TaskState)> {
    let mut rows = Vec::new();
    for scope in workspace::workspace_scopes(&loaded.store, legacy_root) {
        for ws in TaskWorkspace::list(&scope.meta).unwrap_or_default() {
            let Ok(state) = TaskState::load(&ws.state_path()) else {
                continue;
            };
            if state.hidden {
                continue;
            }
            rows.push((scope.display(), ws, state));
        }
    }
    rows.sort_by(|a, b| b.2.updated_at.cmp(&a.2.updated_at));
    rows
}

fn list_tasks(loaded: &LoadedConfig, legacy_root: &Path) -> Result<()> {
    let rows = collect_tasks(loaded, legacy_root);
    if rows.is_empty() {
        println!("还没有任何会话。");
        println!("先跑一个：ai-team run --dir D:\\你的项目 --requirement \"你的需求\"");
        return Ok(());
    }

    println!(
        "{:<16} {:<24} {:<12} {:<6} {}",
        "工作区", "任务", "状态", "打回", "标题"
    );
    println!("{}", "-".repeat(96));
    for (group, ws, state) in rows {
        println!(
            "{:<16} {:<24} {:<12} {:<6} {}",
            protocol::truncate(&group, 14),
            ws.task_id,
            state.status.label(),
            format!("{}", state.reject_count),
            protocol::truncate(&state.title, 30)
        );
    }
    Ok(())
}

fn show_task(
    loaded: &LoadedConfig,
    legacy_root: &Path,
    task: Option<&str>,
    tail: usize,
) -> Result<()> {
    let ws = match task {
        Some(id) => workspace::find_task(&loaded.store, legacy_root, id)
            .with_context(|| format!("找不到任务 {id}"))?,
        None => workspace::latest_task(&loaded.store, legacy_root)?,
    };
    let state = TaskState::load(&ws.state_path())?;

    println!("任务：{}（{}）", state.task_id, state.title);
    println!("状态：{}", state.status.label());
    if state.hidden {
        println!("可见性：已在列表中删除（软删除，文件仍保留）");
    }
    println!("打回：{}/{}", state.reject_count, state.max_reject_count);
    println!("PM 会话：{}", state.pm_session_id);
    println!(
        "开发会话：{}",
        state.dev_session_id.as_deref().unwrap_or("（尚未建立）")
    );
    println!("创建：{}    更新：{}", state.created_at, state.updated_at);
    println!("会话数据：{}", ws.display_root());
    println!("代码目录：{}", ws.code_display());
    if let Some(reason) = &state.last_error {
        println!("最后错误：{reason}");
    }

    println!("\n产物：");
    let artifacts = [
        ("原始需求", ws.input_path()),
        ("需求文档", ws.requirement_doc()),
        ("验收标准", ws.acceptance_doc()),
        ("交接说明", ws.handoff_doc()),
        ("开发报告", ws.dev_report()),
        ("交付摘要", ws.delivery_path()),
    ];
    for (name, path) in artifacts {
        println!("  {} {}  {}", mark(&path), name, relative(&ws, &path));
    }
    for (index, review) in state.artifacts.reviews.iter().enumerate() {
        let path = Path::new(review);
        println!(
            "  {} 检查报告 {}  {}",
            mark(path),
            index + 1,
            path.file_name()
                .map(|n| n.to_string_lossy().to_string())
                .unwrap_or_default()
        );
    }
    let code = ws.code_summary();
    println!(
        "  代码目录  {} 个文件，{:.1} KB",
        code.files,
        code.bytes as f64 / 1024.0
    );

    if !state.history.is_empty() {
        println!("\n最近状态迁移：");
        let start = state.history.len().saturating_sub(8);
        for item in &state.history[start..] {
            println!(
                "  {}  {} -> {}  {}",
                item.at,
                item.from.label(),
                item.to.label(),
                item.reason
            );
        }
    }

    let timeline = ws.timeline_path();
    println!("\n时间线（{} 最后 {} 行）：", timeline.display(), tail);
    for line in timeline::tail_lines(&timeline, tail) {
        println!("  {line}");
    }
    Ok(())
}

fn mark(path: &Path) -> &'static str {
    if path.is_file() {
        "[有]"
    } else if path.is_dir() {
        "[有]"
    } else {
        "[缺]"
    }
}

fn relative(ws: &TaskWorkspace, path: &Path) -> String {
    path.strip_prefix(&ws.root)
        .map(|p| p.display().to_string())
        .unwrap_or_else(|_| path.display().to_string())
}
