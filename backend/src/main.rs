//! ai-team：AI 团队调度器（第一期，纯命令行）。

mod agent;
mod chat;
mod cli;
mod config;
mod doctor;
mod models;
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
use std::path::Path;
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
    let workspace_root = loaded.workspace_root(cli.workspace.as_deref());

    match cli.command {
        Command::Run(args) => {
            let requirement = read_requirement(&args)?;
            let state = orchestrator::run(
                &loaded,
                &workspace_root,
                requirement,
                args.title,
                args.max_reject,
                args.simulate_reject.unwrap_or(0),
            )
            .await?;
            report_outcome(&state, &workspace_root)
        }
        Command::Doctor => {
            let ok = doctor::run(&loaded, &workspace_root).await?;
            Ok(if ok { 0 } else { 2 })
        }
        Command::List => {
            list_tasks(&workspace_root)?;
            Ok(0)
        }
        Command::Show(args) => {
            show_task(&workspace_root, args.task.as_deref(), args.tail)?;
            Ok(0)
        }
        Command::Serve(args) => {
            server::serve(loaded, workspace_root, args.port, args.static_dir).await?;
            Ok(0)
        }
    }
}

fn report_outcome(state: &TaskState, workspace_root: &Path) -> Result<i32> {
    match state.status {
        StageStatus::Delivered => {
            let docs_dir = if workspace_root
                .join(&state.task_id)
                .join("docs/iterations/REQ-001")
                .is_dir()
            {
                "docs/iterations/REQ-001"
            } else {
                "docs"
            };
            println!(
                "\n[完成] 任务 {} 已交付，请按 {docs_dir}/ACCEPTANCE.md 验收。",
                state.task_id
            );
            println!(
                "       任务目录：{}",
                workspace_root.join(&state.task_id).display()
            );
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
            println!(
                "       任务目录：{}",
                workspace_root.join(&state.task_id).display()
            );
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

fn list_tasks(workspace_root: &Path) -> Result<()> {
    let tasks = TaskWorkspace::list(workspace_root)?;
    if tasks.is_empty() {
        println!("工作区里还没有任务：{}", workspace_root.display());
        println!("先跑一个：ai-team run --requirement \"你的需求\"");
        return Ok(());
    }

    println!("{:<24} {:<12} {:<6} {}", "任务", "状态", "打回", "标题");
    println!("{}", "-".repeat(78));
    for ws in tasks {
        match TaskState::load(&ws.state_path()) {
            Ok(state) => println!(
                "{:<24} {:<12} {:<6} {}",
                state.task_id,
                state.status.label(),
                format!("{}", state.reject_count),
                protocol::truncate(&state.title, 30)
            ),
            Err(_) => println!("{:<24} {:<12}", ws.task_id, "状态文件损坏"),
        }
    }
    Ok(())
}

fn show_task(workspace_root: &Path, task: Option<&str>, tail: usize) -> Result<()> {
    let ws = match task {
        Some(id) => TaskWorkspace::open(workspace_root, id)?,
        None => TaskWorkspace::latest(workspace_root)?,
    };
    let state = TaskState::load(&ws.state_path())?;

    println!("任务：{}（{}）", state.task_id, state.title);
    println!("状态：{}", state.status.label());
    println!("打回：{}/{}", state.reject_count, state.max_reject_count);
    println!("PM 会话：{}", state.pm_session_id);
    println!(
        "开发会话：{}",
        state.dev_session_id.as_deref().unwrap_or("（尚未建立）")
    );
    println!("创建：{}    更新：{}", state.created_at, state.updated_at);
    println!("目录：{}", ws.root.display());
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
        "  code/  {} 个文件，{:.1} KB",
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
