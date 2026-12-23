//! ai-team：AI 团队调度器。

mod acp;
mod agent;
mod chat;
mod cli;
mod config;
mod doctor;
mod git;
mod models;
mod notify;
mod opener;
mod orchestrator;
mod procs;
mod prompts;
mod protocol;
mod server;
mod skills;
mod state;
mod store;
mod timeline;
mod turns;
mod workspace;

use anyhow::{Context, Result, bail};
use clap::Parser;
use cli::{Cli, Command};
use config::LoadedConfig;
use state::TaskState;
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
            server::serve(loaded, legacy_root, args.host, args.port, args.static_dir).await?;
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

/// 所有可见会话（跨工作区），按更新时间倒序；软删除的会话不列出。
fn collect_tasks(
    loaded: &LoadedConfig,
    legacy_root: &Path,
) -> Vec<(String, TaskWorkspace, TaskState)> {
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
        println!("先启动服务：ai-team serve，然后在浏览器里打开目录并新建会话。");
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
        ("开发报告", ws.latest_dev_report()),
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
