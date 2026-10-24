//! 运行配置：模型、agent 启动命令、超时、打回上限。

use anyhow::{Context, Result, bail};
use serde::{Deserialize, Serialize};
use std::path::{Path, PathBuf};

pub const DEFAULT_WORKSPACE_ROOT: &str = "../workspace";
pub const DEFAULT_PM_MODEL: &str = "shangtang/glm-5.2";
pub const DEFAULT_DEV_MODEL: &str = "deepseek-v4.1-flash";
pub const DEFAULT_PM_TIMEOUT_MINUTES: u64 = 20;
pub const DEFAULT_DEV_TIMEOUT_MINUTES: u64 = 60;
pub const DEFAULT_MAX_REJECT: u32 = 5;
pub const DEFAULT_ARTIFACT_RETRY: u32 = 2;

/// agent 启动命令：可以是单个字符串（`"pi"`），也可以是数组（`["node", "C:/.../codebuddy"]`）。
#[derive(Debug, Clone, Deserialize, Serialize)]
#[serde(untagged)]
pub enum CommandSpec {
    Single(String),
    Many(Vec<String>),
}

impl CommandSpec {
    pub fn parts(&self) -> Vec<String> {
        match self {
            CommandSpec::Single(s) => vec![s.clone()],
            CommandSpec::Many(v) => v.clone(),
        }
    }
}

#[derive(Debug, Clone, Deserialize, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct AgentConfig {
    /// 启动命令。省略时按角色自动探测（pi / codebuddy）。
    #[serde(default)]
    pub command: Option<CommandSpec>,

    /// 模型标识。省略时不传 --model，由 CLI 自己决定。
    #[serde(default)]
    pub model: Option<String>,

    /// 单次执行超时（分钟）。省略时 PM 默认 20、开发默认 60。
    #[serde(default)]
    pub timeout_minutes: Option<u64>,

    /// 追加到命令行的额外参数（高级用法）。
    #[serde(default)]
    pub extra_args: Vec<String>,
}

impl Default for AgentConfig {
    fn default() -> Self {
        Self {
            command: None,
            model: None,
            timeout_minutes: None,
            extra_args: Vec::new(),
        }
    }
}

impl AgentConfig {
    pub fn timeout_minutes(&self, fallback: u64) -> u64 {
        self.timeout_minutes.unwrap_or(fallback).max(1)
    }
}

#[derive(Debug, Clone, Deserialize, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Config {
    #[serde(default = "default_workspace_root")]
    pub workspace_root: String,

    #[serde(default = "default_pm_agent")]
    pub pm: AgentConfig,

    #[serde(default = "default_dev_agent")]
    pub dev: AgentConfig,

    #[serde(default = "default_max_reject")]
    pub max_reject_count: u32,

    #[serde(default = "default_artifact_retry")]
    pub artifact_retry: u32,
}

impl Default for Config {
    fn default() -> Self {
        Self {
            workspace_root: default_workspace_root(),
            pm: default_pm_agent(),
            dev: default_dev_agent(),
            max_reject_count: default_max_reject(),
            artifact_retry: default_artifact_retry(),
        }
    }
}

fn default_workspace_root() -> String {
    DEFAULT_WORKSPACE_ROOT.to_string()
}

fn default_max_reject() -> u32 {
    DEFAULT_MAX_REJECT
}

fn default_artifact_retry() -> u32 {
    DEFAULT_ARTIFACT_RETRY
}

fn default_pm_agent() -> AgentConfig {
    AgentConfig {
        command: Some(CommandSpec::Single("pi".to_string())),
        model: Some(DEFAULT_PM_MODEL.to_string()),
        timeout_minutes: Some(DEFAULT_PM_TIMEOUT_MINUTES),
        extra_args: Vec::new(),
    }
}

fn default_dev_agent() -> AgentConfig {
    AgentConfig {
        command: Some(CommandSpec::Single("codebuddy".to_string())),
        model: Some(DEFAULT_DEV_MODEL.to_string()),
        timeout_minutes: Some(DEFAULT_DEV_TIMEOUT_MINUTES),
        extra_args: Vec::new(),
    }
}

/// 已加载的配置，同时记住配置文件所在目录（workspaceRoot 相对它解析）。
#[derive(Debug, Clone)]
pub struct LoadedConfig {
    pub config: Config,
    pub path: PathBuf,
    pub base_dir: PathBuf,
    pub existed: bool,
}

impl LoadedConfig {
    pub fn load(path: &Path) -> Result<Self> {
        let existed = path.is_file();
        let base_dir = match path.parent() {
            Some(p) if !p.as_os_str().is_empty() => p.to_path_buf(),
            _ => PathBuf::from("."),
        };

        let config = if existed {
            let raw = std::fs::read_to_string(path)
                .with_context(|| format!("读取配置文件失败：{}", path.display()))?;
            let trimmed = raw.trim_start_matches('\u{feff}');
            serde_json::from_str::<Config>(trimmed)
                .with_context(|| format!("解析配置文件失败（JSON 格式有误）：{}", path.display()))?
        } else {
            Config::default()
        };

        if config.workspace_root.trim().is_empty() {
            bail!("配置项 workspaceRoot 不能为空");
        }

        Ok(Self {
            config,
            path: path.to_path_buf(),
            base_dir,
            existed,
        })
    }

    /// 工作区根目录：命令行覆盖 > 配置项；相对路径按配置文件所在目录解析。
    pub fn workspace_root(&self, override_path: Option<&Path>) -> PathBuf {
        let path = match override_path {
            Some(p) => p.to_path_buf(),
            None => {
                let raw = PathBuf::from(&self.config.workspace_root);
                if raw.is_absolute() {
                    raw
                } else {
                    self.base_dir.join(raw)
                }
            }
        };
        normalize(path)
    }
}

/// 简单规范化：消掉 `.` 与 `..`，不要求路径存在。
pub fn normalize(path: PathBuf) -> PathBuf {
    let mut out = PathBuf::new();
    for component in path.components() {
        use std::path::Component;
        match component {
            Component::CurDir => {}
            Component::ParentDir => {
                if !out.pop() {
                    out.push("..");
                }
            }
            other => out.push(other.as_os_str()),
        }
    }
    if out.as_os_str().is_empty() {
        PathBuf::from(".")
    } else {
        out
    }
}
