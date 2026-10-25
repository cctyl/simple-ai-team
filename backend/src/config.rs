//! 运行配置：模型、agent 启动命令、超时、打回上限。

use anyhow::{Context, Result, bail};
use serde::{Deserialize, Serialize};
use std::path::{Path, PathBuf};

pub const DEFAULT_WORKSPACE_ROOT: &str = "../workspace";
pub const DEFAULT_PM_MODEL: &str = "shangtang/glm-5.2";
pub const DEFAULT_DEV_MODEL: &str = "deepseek-v4.1-flash";
pub const CLI_PI: &str = "pi";
pub const CLI_CODEBUDDY: &str = "codebuddy";

/// CLI 类型：实际启动的命令行 agent，与角色（PM/开发）正交，可任意组合。
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum CliKind {
    Pi,
    Codebuddy,
}

impl CliKind {
    pub fn label(self) -> &'static str {
        match self {
            CliKind::Pi => "Pi",
            CliKind::Codebuddy => "CodeBuddy",
        }
    }

    /// 小写标识（与 serde 序列化一致），供 API 与日志使用。
    pub fn as_str(self) -> &'static str {
        match self {
            CliKind::Pi => "pi",
            CliKind::Codebuddy => "codebuddy",
        }
    }

    /// 默认可执行程序名（也是 npm 全局回退的主 bin 名）。
    pub fn default_program(self) -> &'static str {
        match self {
            CliKind::Pi => CLI_PI,
            CliKind::Codebuddy => CLI_CODEBUDDY,
        }
    }

    /// PATH 找不到时，npm 全局目录回退要找的包与 bin 名。
    pub fn npm_fallback(self) -> (&'static [&'static str], &'static [&'static str]) {
        match self {
            CliKind::Pi => (
                &["pi"],
                &["@earendil-works/pi-coding-agent"],
            ),
            CliKind::Codebuddy => (
                &["codebuddy", "cbc"],
                &["@tencent-ai/codebuddy-code"],
            ),
        }
    }

    /// 从 command 首参数推断 CLI 类型；识别不出来返回 None。
    pub fn from_program(head: &str) -> Option<Self> {
        let head = head.trim().to_ascii_lowercase();
        let name = head
            .rsplit(['/', '\\'])
            .next()
            .unwrap_or(&head)
            .trim_end_matches(".exe")
            .trim_end_matches(".cmd")
            .trim_end_matches(".bat");
        match name {
            CLI_PI => Some(CliKind::Pi),
            CLI_CODEBUDDY | "cbc" => Some(CliKind::Codebuddy),
            _ => None,
        }
    }

    pub fn parse(value: &str) -> Option<Self> {
        match value.trim().to_ascii_lowercase().as_str() {
            "pi" => Some(CliKind::Pi),
            "codebuddy" | "cbc" => Some(CliKind::Codebuddy),
            _ => None,
        }
    }
}
pub const DEFAULT_PM_TIMEOUT_MINUTES: u64 = 20;
pub const DEFAULT_DEV_TIMEOUT_MINUTES: u64 = 60;
pub const DEFAULT_MAX_REJECT: u32 = 5;
pub const DEFAULT_ARTIFACT_RETRY: u32 = 2;

/// agent 启动命令：可以是单个字符串（`"pi"`），也可以是数组（`["node", "C:/.../codebuddy"]`）。
#[derive(Debug, Clone, PartialEq, Eq, Deserialize, Serialize)]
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
    /// CLI 类型（`pi` / `codebuddy`）。省略时从 command 首参数推断，再兜底角色默认值。
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub cli: Option<CliKind>,

    /// 启动命令。省略时按 CLI 类型自动探测（pi / codebuddy）。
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
            cli: None,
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

    /// 实际使用的 CLI 类型：显式配置 > command 首参数推断 > 角色默认值。
    pub fn cli_kind(&self, fallback: CliKind) -> CliKind {
        self.cli.unwrap_or_else(|| {
            self.command
                .as_ref()
                .and_then(|spec| spec.parts().first().cloned())
                .and_then(|head| CliKind::from_program(&head))
                .unwrap_or(fallback)
        })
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
        cli: None,
        command: Some(CommandSpec::Single("pi".to_string())),
        model: Some(DEFAULT_PM_MODEL.to_string()),
        timeout_minutes: Some(DEFAULT_PM_TIMEOUT_MINUTES),
        extra_args: Vec::new(),
    }
}

fn default_dev_agent() -> AgentConfig {
    AgentConfig {
        cli: None,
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

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn cli_kind_from_program_handles_common_names() {
        assert_eq!(CliKind::from_program("pi"), Some(CliKind::Pi));
        assert_eq!(CliKind::from_program("codebuddy"), Some(CliKind::Codebuddy));
        assert_eq!(CliKind::from_program("cbc"), Some(CliKind::Codebuddy));
        assert_eq!(
            CliKind::from_program("C:/npm/codebuddy.cmd"),
            Some(CliKind::Codebuddy)
        );
        assert_eq!(CliKind::from_program("pi.exe"), Some(CliKind::Pi));
        assert_eq!(CliKind::from_program("my-agent"), None);
    }

    #[test]
    fn cli_kind_inference_falls_back_to_role_default() {
        let mut cfg = AgentConfig::default();
        assert_eq!(cfg.cli_kind(CliKind::Pi), CliKind::Pi);
        assert_eq!(cfg.cli_kind(CliKind::Codebuddy), CliKind::Codebuddy);

        cfg.command = Some(CommandSpec::Single("codebuddy".to_string()));
        assert_eq!(cfg.cli_kind(CliKind::Pi), CliKind::Codebuddy);

        cfg.cli = Some(CliKind::Pi);
        assert_eq!(cfg.cli_kind(CliKind::Codebuddy), CliKind::Pi);
    }

    #[test]
    fn cli_field_round_trips_in_json() {
        let cfg: AgentConfig =
            serde_json::from_str(r#"{"cli":"codebuddy","model":"m1"}"#).unwrap();
        assert_eq!(cfg.cli, Some(CliKind::Codebuddy));
        assert_eq!(cfg.cli_kind(CliKind::Pi), CliKind::Codebuddy);

        // 旧配置没有 cli 字段也能解析，推断不受影响。
        let legacy: AgentConfig = serde_json::from_str(r#"{"command":"pi"}"#).unwrap();
        assert_eq!(legacy.cli, None);
        assert_eq!(legacy.cli_kind(CliKind::Codebuddy), CliKind::Pi);
    }
}
