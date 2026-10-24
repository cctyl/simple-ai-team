//! 命令行参数定义。

use clap::{Args, Parser, Subcommand};
use std::path::PathBuf;

#[derive(Debug, Parser)]
#[command(
    name = "ai-team",
    version,
    about = "AI 团队调度器（第一期）：PM(Pi) 与开发(CodeBuddy) 的自动闭环",
    long_about = "命令行一条命令跑完：需求 -> PM 产出文档 -> 开发实现 -> PM 检查 -> 打回修复 -> 交付。\n\
                  也可以 ai-team serve 启动 Web 界面，在浏览器里聊天、确认文档、查看进度与验收。\n\
                  所有产物落在 workspace/<task-id>/。"
)]
pub struct Cli {
    /// 配置文件路径（默认为当前目录下的 config.json）
    #[arg(long, global = true, default_value = "config.json")]
    pub config: PathBuf,

    /// 覆盖工作区根目录（默认取配置里的 workspaceRoot）
    #[arg(long, global = true)]
    pub workspace: Option<PathBuf>,

    #[command(subcommand)]
    pub command: Command,
}

#[derive(Debug, Subcommand)]
pub enum Command {
    /// 自动跑完一次交付闭环（无人值守）
    Run(RunArgs),
    /// 环境自检：探测 pi / codebuddy、模型配置、目录可写（不消耗模型额度）
    Doctor,
    /// 列出历史任务
    List,
    /// 查看某个任务的状态与产物
    Show(ShowArgs),
    /// 启动 Web 服务（REST + SSE + 静态页面）
    Serve(ServeArgs),
}

#[derive(Debug, Args)]
pub struct ServeArgs {
    /// 监听端口（只绑 127.0.0.1）
    #[arg(long, default_value_t = 8787)]
    pub port: u16,

    /// 前端构建产物目录（默认为 config 同级的 ../web/dist）
    #[arg(long)]
    pub static_dir: Option<PathBuf>,
}

#[derive(Debug, Args)]
pub struct RunArgs {
    /// 需求文本。与 --requirement-file 二选一；两者都不给时从标准输入读取
    #[arg(long, conflicts_with = "requirement_file")]
    pub requirement: Option<String>,

    /// 需求文件路径（UTF-8 文本）
    #[arg(long)]
    pub requirement_file: Option<PathBuf>,

    /// 任务标题（默认取需求首行）
    #[arg(long)]
    pub title: Option<String>,

    /// 覆盖配置里的打回上限
    #[arg(long)]
    pub max_reject: Option<u32>,

    /// 【调试】强制前 N 次检查判定为 FAIL，用于验证「打回 → 续聊修复 → 再检查」链路。
    /// 会在检查报告中追加一个明确标注的模拟打回项。
    #[arg(long, hide = true)]
    pub simulate_reject: Option<u32>,
}

#[derive(Debug, Args)]
pub struct ShowArgs {
    /// 任务 ID（workspace 下的目录名）；省略时取最近修改的任务
    pub task: Option<String>,

    /// 时间线显示的尾部行数
    #[arg(long, default_value_t = 30)]
    pub tail: usize,
}
