//! 命令行参数定义。

use clap::{Args, Parser, Subcommand};
use std::path::PathBuf;

#[derive(Debug, Parser)]
#[command(
    name = "ai-team",
    version,
    about = "AI 团队调度器：PM 与开发的聊天式协作（CLI 可选 pi / codebuddy / opencode）",
    long_about = "ai-team serve 启动 Web 界面：在浏览器里打开目录、和 PM 聊天，\n\
                  PM 判断需要写代码时直接派给开发，检查通过即交付。\n\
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
    /// 环境自检：探测各角色 ACP agent 握手、模型配置、目录可写（不消耗模型额度）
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
    /// 监听端口
    #[arg(long, default_value_t = 8787)]
    pub port: u16,

    /// 监听地址：默认 0.0.0.0（所有网卡），手机等局域网设备才能连上；
    /// 只希望本机访问时传 127.0.0.1
    #[arg(long, default_value = "0.0.0.0")]
    pub host: String,

    /// 前端构建产物目录（默认为 config 同级的 ../web/dist）
    #[arg(long)]
    pub static_dir: Option<PathBuf>,
}

#[derive(Debug, Args)]
pub struct ShowArgs {
    /// 任务 ID（元数据目录名）；省略时取最近更新的任务
    pub task: Option<String>,

    /// 时间线显示的尾部行数
    #[arg(long, default_value_t = 30)]
    pub tail: usize,
}
