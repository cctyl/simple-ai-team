//! 命令行参数定义。

use clap::{Args, Parser, Subcommand};
use std::path::PathBuf;

#[derive(Debug, Parser)]
#[command(
    name = "ai-team",
    version,
    about = "AI 团队调度器：PM(Pi) 与开发(CodeBuddy) 的自动闭环",
    long_about = "命令行一条命令跑完：需求 -> PM 产出文档 -> 开发实现 -> PM 检查 -> 打回修复 -> 交付。\n\
                  也可以 ai-team serve 启动 Web 界面，在浏览器里打开目录、聊天、确认文档与验收。\n\
                  会话数据落在目标项目的 .ai-team/ 下，代码直接写在该项目目录里。"
)]
pub struct Cli {
    /// 配置文件路径（默认为当前目录下的 config.json）
    #[arg(long, global = true, default_value = "config.json")]
    pub config: PathBuf,

    /// 覆盖旧布局任务根目录（默认取配置里的 workspaceRoot）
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
    Doctor(DoctorArgs),
    /// 列出历史任务（按工作区分组）
    List,
    /// 查看某个任务的状态与产物
    Show(ShowArgs),
    /// 启动 Web 服务（REST + SSE + 静态页面）
    Serve(ServeArgs),
}

#[derive(Debug, Args)]
pub struct DoctorArgs {
    /// 顺带检查这个目录能否作为工作目录（默认为当前目录之外的旧布局根）
    #[arg(long)]
    pub dir: Option<PathBuf>,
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

    /// 目标项目目录（代码写在这里，会话数据落在其中的 .ai-team/）；默认为当前目录
    #[arg(long)]
    pub dir: Option<PathBuf>,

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
    /// 任务 ID（元数据目录名）；省略时取最近更新的任务
    pub task: Option<String>,

    /// 时间线显示的尾部行数
    #[arg(long, default_value_t = 30)]
    pub tail: usize,
}
