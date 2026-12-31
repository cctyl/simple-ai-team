//! 运行配置：模型、agent 启动命令、超时、打回上限。
//!
//! 两层来源：`config.json` 是静态配置（跟仓库走），设置库（SQLite，见 `store.rs`）存
//! 运行期频繁调整的 CLI/模型/超时。加载时先读文件，再用库里的行覆盖同名项。

use crate::store::{self, SettingsStore};
use anyhow::{Context, Result, bail};
use serde::{Deserialize, Serialize};
use std::path::{Path, PathBuf};

pub const DEFAULT_WORKSPACE_ROOT: &str = "../workspace";
pub const DEFAULT_PM_MODEL: &str = "shangtang/glm-5.2";
pub const DEFAULT_DEV_MODEL: &str = "deepseek-v4.1-flash";
pub const CLI_PI: &str = "pi";
pub const CLI_CODEBUDDY: &str = "codebuddy";
pub const CLI_OPENCODE: &str = "opencode";

/// CLI 类型：实际启动的命令行 agent，与角色（PM/开发）正交，可任意组合。
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum CliKind {
    Pi,
    Codebuddy,
    Opencode,
}

impl CliKind {
    pub fn label(self) -> &'static str {
        match self {
            CliKind::Pi => "Pi",
            CliKind::Codebuddy => "CodeBuddy",
            CliKind::Opencode => "OpenCode",
        }
    }

    /// 小写标识（与 serde 序列化一致），供 API 与日志使用。
    pub fn as_str(self) -> &'static str {
        match self {
            CliKind::Pi => "pi",
            CliKind::Codebuddy => "codebuddy",
            CliKind::Opencode => "opencode",
        }
    }

    /// 默认可执行程序名（也是 npm 全局回退的主 bin 名）。
    pub fn default_program(self) -> &'static str {
        match self {
            CliKind::Pi => CLI_PI,
            CliKind::Codebuddy => CLI_CODEBUDDY,
            CliKind::Opencode => CLI_OPENCODE,
        }
    }

    /// PATH 找不到时，npm 全局目录回退要找的包与 bin 名。
    pub fn npm_fallback(self) -> (&'static [&'static str], &'static [&'static str]) {
        match self {
            CliKind::Pi => (&["pi"], &["@earendil-works/pi-coding-agent"]),
            CliKind::Codebuddy => (&["codebuddy", "cbc"], &["@tencent-ai/codebuddy-code"]),
            CliKind::Opencode => (&["opencode"], &["@opencode/cli"]),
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
            CLI_OPENCODE => Some(CliKind::Opencode),
            _ => None,
        }
    }

    pub fn parse(value: &str) -> Option<Self> {
        match value.trim().to_ascii_lowercase().as_str() {
            "pi" => Some(CliKind::Pi),
            "codebuddy" | "cbc" => Some(CliKind::Codebuddy),
            "opencode" => Some(CliKind::Opencode),
            _ => None,
        }
    }
}
pub const DEFAULT_MAX_REJECT: u32 = 3;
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
    /// CLI 类型（`pi` / `codebuddy` / `opencode`）。省略时从 command 首参数推断，再兜底角色默认值。
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub cli: Option<CliKind>,

    /// 启动命令。省略时按 CLI 类型自动探测（pi / codebuddy / opencode）。
    /// 这是给某个 CLI 写的覆盖项，归属由 `command_cli` 记录。
    #[serde(default)]
    pub command: Option<CommandSpec>,

    /// `command` 实际属于哪个 CLI：取配置里的 `cli`，省略时按 command 首参数推断，
    /// 都认不出来就归到角色默认 CLI。设置面板切换 CLI 只改 `cli`，不改这里；
    /// 运行期只采用与当前 CLI 匹配的 command，避免沿用上一个 agent 的适配器命令。
    #[serde(skip)]
    pub command_cli: Option<CliKind>,

    /// 模型标识。模型平时存在设置库（`store.rs`），`config.json` 不写它；
    /// 这里保留字段只为兼容旧配置：库里没有该角色的行时才用它，
    /// 文件与库都没有就不传 `--model`，由 CLI 自己决定。
    #[serde(default)]
    pub model: Option<String>,

    /// 追加到命令行的额外参数（高级用法）。
    #[serde(default)]
    pub extra_args: Vec<String>,
}

impl Default for AgentConfig {
    fn default() -> Self {
        Self {
            cli: None,
            command: None,
            command_cli: None,
            model: None,
            extra_args: Vec::new(),
        }
    }
}

impl AgentConfig {
    /// 实际使用的 CLI 类型：显式配置 > command 首参数推断 > 角色默认值。
    pub fn cli_kind(&self, fallback: CliKind) -> CliKind {
        self.cli
            .or_else(|| {
                self.command
                    .as_ref()
                    .and_then(|spec| spec.parts().first().cloned())
                    .and_then(|head| CliKind::from_program(head.trim()))
            })
            .unwrap_or(fallback)
    }

    /// 记录 `command` 归属的 CLI。必须在 `cli` 被设置覆盖前调用一次；
    /// 已记录的归属不会因切换 CLI 而丢失，切回原 CLI 时命令还能恢复使用。
    pub fn bind_command_cli(&mut self, fallback: CliKind) {
        if self.command.is_some() && self.command_cli.is_none() {
            self.command_cli = Some(self.cli_kind(fallback));
        }
    }

    /// 当前 CLI 真正生效的启动命令覆盖：`command` 不是给这个 CLI 配的就返回 None。
    pub fn command_for(&self, cli: CliKind) -> Option<&CommandSpec> {
        let spec = self.command.as_ref()?;
        match self.command_cli {
            Some(bound) if bound != cli => None,
            _ => Some(spec),
        }
    }

    /// 用设置库/设置面板的值覆盖：CLI 类型、模型。
    ///
    /// `command` 保持原样并保留它的 CLI 归属；实际解析启动命令时通过
    /// [`command_for`](Self::command_for) 只取当前 CLI 的覆盖，切到别的 agent
    /// （无论是 pi、codebuddy 还是任何自定义适配器）自动回到新 CLI 的预设/自动探测。
    pub fn apply_settings(&mut self, role: Role, settings: &AgentSettings) {
        self.bind_command_cli(role.default_cli());
        self.cli = Some(settings.cli);
        self.model = settings.model.clone();
    }
}

/// 角色：设置库按角色存一行，一个任务里 PM 与开发各一份。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Role {
    Pm,
    Dev,
    /// 独立测试角色（检查通过后按用例执行验收）。
    Test,
}

impl Role {
    /// 落库标识（与 API、日志一致的小写形式）。
    pub fn as_str(self) -> &'static str {
        match self {
            Role::Pm => "pm",
            Role::Dev => "dev",
            Role::Test => "test",
        }
    }

    pub fn label(self) -> &'static str {
        match self {
            Role::Pm => "PM",
            Role::Dev => "开发",
            Role::Test => "测试",
        }
    }

    /// 该角色未配置 CLI 时的兜底类型（与内置默认值一致）。
    pub fn default_cli(self) -> CliKind {
        match self {
            Role::Pm => CliKind::Pi,
            Role::Dev => CliKind::Codebuddy,
            Role::Test => CliKind::Codebuddy,
        }
    }

    pub fn parse(value: &str) -> Option<Self> {
        match value.trim().to_ascii_lowercase().as_str() {
            "pm" => Some(Role::Pm),
            "dev" => Some(Role::Dev),
            "test" => Some(Role::Test),
            _ => None,
        }
    }
}

/// 设置面板可编辑的两项，同时也是设置库 `agent_settings` 表的一行。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct AgentSettings {
    pub cli: CliKind,
    /// `None` 表示交给 CLI 自选模型。
    pub model: Option<String>,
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

    /// 独立测试角色：不配时跟随开发的 CLI/模型（`test_plan` 里按此回退）。
    #[serde(default = "default_test_agent")]
    pub test: AgentConfig,

    #[serde(default = "default_max_reject")]
    pub max_reject_count: u32,

    #[serde(default = "default_artifact_retry")]
    pub artifact_retry: u32,

    /// 开发会话上下文超过这个 token 数时，派发前先压缩（0 = 关闭自动压缩）。
    #[serde(default = "default_compact_tokens")]
    pub compact_tokens: u64,

    /// 拿不到 token 数时的兜底：上一轮开发日志超过这个字节数也压缩。
    #[serde(default = "default_compact_log_bytes")]
    pub compact_log_bytes: u64,

    /// 设置库（SQLite）路径。省略时用 `data/ai-team.db`，相对配置文件目录解析。
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub settings_db: Option<String>,
}

impl Default for Config {
    fn default() -> Self {
        Self {
            workspace_root: default_workspace_root(),
            pm: default_pm_agent(),
            dev: default_dev_agent(),
            test: default_test_agent(),
            max_reject_count: default_max_reject(),
            artifact_retry: default_artifact_retry(),
            compact_tokens: default_compact_tokens(),
            compact_log_bytes: default_compact_log_bytes(),
            settings_db: None,
        }
    }
}

impl Config {
    pub fn agent_mut(&mut self, role: Role) -> &mut AgentConfig {
        match role {
            Role::Pm => &mut self.pm,
            Role::Dev => &mut self.dev,
            Role::Test => &mut self.test,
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

/// 默认 15 万 tokens：256k 窗口的约 60%，再大就该压了。
fn default_compact_tokens() -> u64 {
    150_000
}

/// 日志兜底阈值 4 MiB：没有 token 数时，单轮开发/修复日志到这个量级也说明上下文不小。
fn default_compact_log_bytes() -> u64 {
    4 * 1024 * 1024
}

// 注意：`command` 不再写死 CLI 本体（"pi"/"codebuddy"）。ACP 模式下 pi 必须经
// pi-acp 适配器、codebuddy 必须带 --acp；这些预设由 `acp::session::resolve_acp_command`
// 按 CLI 类型补齐。`command` 只留给用户写自定义适配器命令（如 ["node","…/pi-acp/dist/index.js"]）。
fn default_pm_agent() -> AgentConfig {
    AgentConfig {
        cli: None,
        command: None,
        command_cli: None,
        model: Some(DEFAULT_PM_MODEL.to_string()),
        extra_args: Vec::new(),
    }
}

fn default_dev_agent() -> AgentConfig {
    AgentConfig {
        cli: None,
        command: None,
        command_cli: None,
        model: Some(DEFAULT_DEV_MODEL.to_string()),
        extra_args: Vec::new(),
    }
}

fn default_test_agent() -> AgentConfig {
    AgentConfig {
        cli: None,
        command: None,
        command_cli: None,
        model: Some(DEFAULT_DEV_MODEL.to_string()),
        extra_args: Vec::new(),
    }
}

/// 测试角色在设置库里只存 CLI/模型（没有自己的 `command`），但设置库里有 `test` 行时
/// 不再整体继承开发；若测试与开发是同一个 CLI，就复用该 CLI 实际生效的 ACP 启动命令。
///
/// 否则 pi 的本地适配器路径只配在 `pm`/`dev` 上，测试会回落到 PATH 里的另一份
/// `pi-acp`（例如旧的 npm 全局安装），三个角色跑的不是同一个适配器。
fn inherit_dev_command_for_test(config: &mut Config) {
    let dev_cli = config.dev.cli_kind(Role::Dev.default_cli());
    let test_cli = config.test.cli_kind(Role::Test.default_cli());
    if config.test.command_for(test_cli).is_some() {
        return;
    }
    if dev_cli == test_cli {
        let inherited = config.dev.command_for(dev_cli).cloned();
        config.test.command_cli = inherited.as_ref().map(|_| dev_cli);
        config.test.command = inherited;
    }
}

/// 已加载的配置，同时记住配置文件所在目录（workspaceRoot 相对它解析）
/// 与它的设置库（模型等运行期设置存 SQLite）。
#[derive(Debug, Clone)]
pub struct LoadedConfig {
    pub config: Config,
    pub path: PathBuf,
    pub base_dir: PathBuf,
    pub existed: bool,
    pub store: SettingsStore,
}

impl LoadedConfig {
    pub fn load(path: &Path) -> Result<Self> {
        let existed = path.is_file();
        let base_dir = match path.parent() {
            Some(p) if !p.as_os_str().is_empty() => p.to_path_buf(),
            _ => PathBuf::from("."),
        };

        // 配置文件里是否显式写了 `test` 角色（用于「没单独配时跟随开发」的判定）。
        let mut test_in_file = false;
        let mut config = if existed {
            let raw = std::fs::read_to_string(path)
                .with_context(|| format!("读取配置文件失败：{}", path.display()))?;
            let trimmed = raw.trim_start_matches('\u{feff}');
            test_in_file = serde_json::from_str::<serde_json::Value>(trimmed)
                .ok()
                .and_then(|value| value.get("test").cloned())
                .is_some();
            serde_json::from_str::<Config>(trimmed)
                .with_context(|| format!("解析配置文件失败（JSON 格式有误）：{}", path.display()))?
        } else {
            Config::default()
        };

        if config.workspace_root.trim().is_empty() {
            bail!("配置项 workspaceRoot 不能为空");
        }

        let store = SettingsStore::new(settings_db_path(&config, &base_dir));
        // 先把配置文件里各角色的 command 绑定到它原本所属的 CLI，再用设置库覆盖 CLI/模型；
        // 这样切换 CLI 后旧 CLI 的启动命令不会跟着跑，切回原 CLI 也还能恢复。
        for role in [Role::Pm, Role::Dev, Role::Test] {
            config.agent_mut(role).bind_command_cli(role.default_cli());
        }
        // 库里的行覆盖文件里的同名项；库不可用（首次运行、权限不足）就退回文件配置，
        // 不能让设置面板的问题挡住整个调度器。
        let mut test_explicit = test_in_file;
        match store.load_all() {
            Ok(items) => {
                for (role, settings) in items {
                    if role == Role::Test {
                        test_explicit = true;
                    }
                    config.agent_mut(role).apply_settings(role, &settings);
                }
            }
            Err(err) => {
                eprintln!("[配置] 读取设置库失败，暂时沿用 config.json：{err:#}");
            }
        }
        // 测试角色没有在配置文件或设置库里单独配置时，完整跟随开发（含 ACP 启动命令）。
        if !test_explicit {
            config.test = config.dev.clone();
        } else {
            inherit_dev_command_for_test(&mut config);
        }

        Ok(Self {
            config,
            path: path.to_path_buf(),
            base_dir,
            existed,
            store,
        })
    }

    /// 把设置写进设置库并同步内存（config.json 不再被改写）。
    /// 整批落库成功后才更新内存，避免只生效一半。
    pub fn save_settings(&mut self, items: &[(Role, AgentSettings)]) -> Result<()> {
        self.store.save(items)?;
        for (role, settings) in items {
            self.config.agent_mut(*role).apply_settings(*role, settings);
        }
        Ok(())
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

/// 设置库位置：配置项 `settingsDb` > 默认 `<base_dir>/data/ai-team.db`。
/// 相对路径按配置文件所在目录解析（与 workspaceRoot 一致）。
fn settings_db_path(config: &Config, base_dir: &Path) -> PathBuf {
    let raw = config
        .settings_db
        .as_deref()
        .map(str::trim)
        .filter(|p| !p.is_empty());
    match raw {
        Some(raw) => {
            let path = PathBuf::from(raw);
            normalize(if path.is_absolute() {
                path
            } else {
                base_dir.join(path)
            })
        }
        None => normalize(store::default_db_path(base_dir)),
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
    fn test_role_inherits_dev_command_when_not_configured() {
        let dir = std::env::temp_dir().join(format!("ai-team-cfg-test-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let cfg_path = dir.join("config.json");
        std::fs::write(
            &cfg_path,
            r#"{
                "workspaceRoot": "../workspace",
                "pm": {"cli": "pi", "command": ["node", "d:/project/pi-acp/dist/index.js"]},
                "dev": {"cli": "pi", "command": ["node", "d:/project/pi-acp/dist/index.js"]}
            }"#,
        )
        .unwrap();
        let loaded = LoadedConfig::load(&cfg_path).unwrap();
        assert_eq!(loaded.config.test.cli, Some(CliKind::Pi));
        assert_eq!(loaded.config.test.command, loaded.config.dev.command);
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn explicit_test_settings_reuse_dev_command_for_same_cli() {
        let dev_command = CommandSpec::Many(vec![
            "node".to_string(),
            "d:/project/pi-acp/dist/index.js".to_string(),
        ]);
        let mut config = Config::default();
        config.dev.cli = Some(CliKind::Pi);
        config.dev.command = Some(dev_command.clone());
        // 设置库只写 CLI/模型，没有 command；测试与开发同为 pi。
        config.test.cli = Some(CliKind::Pi);
        config.test.model = Some("shangtang-lite/sensenova-6.8-flash-lite".to_string());
        inherit_dev_command_for_test(&mut config);
        assert_eq!(config.test.command, Some(dev_command));
        assert_eq!(
            config.test.model.as_deref(),
            Some("shangtang-lite/sensenova-6.8-flash-lite"),
            "继承命令不应覆盖测试自己的模型"
        );
    }

    #[test]
    fn explicit_test_settings_do_not_reuse_dev_command_for_other_cli() {
        let mut config = Config::default();
        config.dev.cli = Some(CliKind::Pi);
        config.dev.command = Some(CommandSpec::Many(vec![
            "node".to_string(),
            "d:/project/pi-acp/dist/index.js".to_string(),
        ]));
        config.test.cli = Some(CliKind::Codebuddy);
        inherit_dev_command_for_test(&mut config);
        assert_eq!(
            config.test.command, None,
            "测试改用 CodeBuddy 时不能继承 pi 的适配器命令"
        );
    }

    #[test]
    fn explicit_test_settings_keep_own_command() {
        let mut config = Config::default();
        config.dev.cli = Some(CliKind::Pi);
        config.dev.command = Some(CommandSpec::Single("pi-acp".to_string()));
        config.test.cli = Some(CliKind::Pi);
        config.test.command = Some(CommandSpec::Many(vec![
            "node".to_string(),
            "D:/other/pi-acp/dist/index.js".to_string(),
        ]));
        let own = config.test.command.clone();
        inherit_dev_command_for_test(&mut config);
        assert_eq!(config.test.command, own, "测试显式配置的命令优先");
    }

    #[test]
    fn test_role_round_trips() {
        assert_eq!(Role::parse(" Test "), Some(Role::Test));
        assert_eq!(Role::Test.as_str(), "test");
        assert_eq!(Role::Test.label(), "测试");
        let cfg = Config::default();
        assert!(cfg.test.model.is_some(), "测试角色要有默认模型");
    }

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
        assert_eq!(CliKind::from_program("opencode"), Some(CliKind::Opencode));
        assert_eq!(
            CliKind::from_program("C:/npm/opencode.cmd"),
            Some(CliKind::Opencode)
        );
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
        let cfg: AgentConfig = serde_json::from_str(r#"{"cli":"codebuddy","model":"m1"}"#).unwrap();
        assert_eq!(cfg.cli, Some(CliKind::Codebuddy));
        assert_eq!(cfg.cli_kind(CliKind::Pi), CliKind::Codebuddy);

        // 旧配置没有 cli 字段也能解析，推断不受影响。
        let legacy: AgentConfig = serde_json::from_str(r#"{"command":"pi"}"#).unwrap();
        assert_eq!(legacy.cli, None);
        assert_eq!(legacy.cli_kind(CliKind::Codebuddy), CliKind::Pi);
    }

    fn settings(cli: CliKind, model: Option<&str>) -> AgentSettings {
        AgentSettings {
            cli,
            model: model.map(str::to_string),
        }
    }

    #[test]
    fn apply_settings_overrides_cli_and_model() {
        let mut agent = AgentConfig::default();
        agent.apply_settings(Role::Pm, &settings(CliKind::Codebuddy, Some("m1")));
        assert_eq!(agent.cli, Some(CliKind::Codebuddy));
        assert_eq!(agent.model.as_deref(), Some("m1"));

        // 空模型 = 交回 CLI 自选
        agent.apply_settings(Role::Pm, &settings(CliKind::Codebuddy, None));
        assert_eq!(agent.model, None);
    }

    #[test]
    fn apply_settings_command_belongs_to_original_cli_only() {
        let mut agent = AgentConfig {
            command: Some(CommandSpec::Single("codebuddy".to_string())),
            ..Default::default()
        };
        agent.apply_settings(Role::Pm, &settings(CliKind::Pi, None));
        assert!(
            agent.command_for(CliKind::Pi).is_none(),
            "codebuddy 的命令不能给 pi 使用"
        );
        assert!(
            agent.command_for(CliKind::Codebuddy).is_some(),
            "切回原 CLI 仍能恢复原命令"
        );
        assert_eq!(agent.cli, Some(CliKind::Pi));
    }

    #[test]
    fn apply_settings_drops_command_bound_to_previous_cli_for_any_adapter() {
        // 配置里的 cli 声明了命令归属；无论适配器命令长什么样（node 脚本、
        // 任意 agent 的适配器路径），切到别的 CLI 都不沿用。
        let adapter = CommandSpec::Many(vec![
            "node".to_string(),
            "d:/any/agent-adapter/dist/index.js".to_string(),
        ]);
        let mut agent = AgentConfig {
            cli: Some(CliKind::Opencode),
            command: Some(adapter.clone()),
            ..Default::default()
        };
        agent.apply_settings(Role::Dev, &settings(CliKind::Codebuddy, None));
        assert_eq!(agent.command_for(CliKind::Codebuddy), None);
        assert_eq!(agent.command_for(CliKind::Opencode), Some(&adapter));

        let mut agent = AgentConfig {
            cli: Some(CliKind::Codebuddy),
            command: Some(adapter),
            ..Default::default()
        };
        agent.apply_settings(Role::Dev, &settings(CliKind::Codebuddy, None));
        assert!(
            agent.command_for(CliKind::Codebuddy).is_some(),
            "同 CLI 的自定义适配器命令保持生效"
        );
    }

    #[test]
    fn apply_settings_binds_unlabelled_command_to_role_default_cli() {
        // 没写 cli、首参数是 node 看不出 CLI 的命令，归到角色默认 CLI；
        // 切到别的 CLI 时同样不会被误用。
        let mut agent = AgentConfig {
            command: Some(CommandSpec::Many(vec![
                "node".to_string(),
                "C:/x/pi-acp/dist/index.js".to_string(),
            ])),
            ..Default::default()
        };
        agent.apply_settings(Role::Pm, &settings(CliKind::Pi, None));
        assert!(agent.command_for(CliKind::Pi).is_some());
        agent.apply_settings(Role::Pm, &settings(CliKind::Codebuddy, None));
        assert!(agent.command_for(CliKind::Codebuddy).is_none());
    }

    #[test]
    fn settings_db_path_follows_config_dir_or_explicit_value() {
        let base = Path::new("backend");
        assert_eq!(
            settings_db_path(&Config::default(), base),
            PathBuf::from("backend/data/ai-team.db")
        );

        let cfg = Config {
            settings_db: Some("store/settings.db".to_string()),
            ..Config::default()
        };
        assert_eq!(
            settings_db_path(&cfg, base),
            PathBuf::from("backend/store/settings.db")
        );
    }

    #[test]
    fn load_merges_settings_db_over_file() {
        let dir = std::env::temp_dir().join(format!("ai-team-config-test-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let path = dir.join("config.json");
        std::fs::write(
            &path,
            r#"{"workspaceRoot":"../ws","pm":{"model":"file-pm"},"dev":{"model":"file-dev"}}"#,
        )
        .unwrap();

        let loaded = LoadedConfig::load(&path).unwrap();
        assert_eq!(loaded.config.pm.model.as_deref(), Some("file-pm"));

        // 库里只存了 PM：PM 被覆盖，开发继续用配置文件里的值。
        let store = SettingsStore::new(settings_db_path(&Config::default(), &dir));
        store
            .save(&[(Role::Pm, settings(CliKind::Codebuddy, Some("db-pm")))])
            .unwrap();

        let loaded = LoadedConfig::load(&path).unwrap();
        assert_eq!(loaded.config.pm.model.as_deref(), Some("db-pm"));
        assert_eq!(loaded.config.pm.cli, Some(CliKind::Codebuddy));
        assert_eq!(loaded.config.dev.model.as_deref(), Some("file-dev"));
    }

    #[test]
    fn load_ignores_file_command_after_settings_switch_cli() {
        let dir =
            std::env::temp_dir().join(format!("ai-team-config-switch-test-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let path = dir.join("config.json");
        std::fs::write(
            &path,
            r#"{
                "workspaceRoot": "../ws",
                "pm": {"cli": "pi", "command": ["node", "d:/project/pi-acp/dist/index.js"]},
                "dev": {"cli": "codebuddy"}
            }"#,
        )
        .unwrap();
        let store = SettingsStore::new(settings_db_path(&Config::default(), &dir));
        store
            .save(&[(
                Role::Pm,
                settings(CliKind::Codebuddy, Some("glm-5.3-flash")),
            )])
            .unwrap();

        let loaded = LoadedConfig::load(&path).unwrap();
        assert_eq!(loaded.config.pm.cli, Some(CliKind::Codebuddy));
        assert!(
            loaded.config.pm.command_for(CliKind::Codebuddy).is_none(),
            "切到 codebuddy 后不能沿用配置文件里 pi 的启动命令"
        );
        assert!(
            loaded.config.pm.command_for(CliKind::Pi).is_some(),
            "原 pi 命令仍保留，切回 pi 时可用"
        );
        let _ = std::fs::remove_dir_all(&dir);
    }
}
