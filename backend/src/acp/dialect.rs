//! ACP 方言适配：各 Agent 对 ACP 的非标准扩展与差异集中在这里。
//!
//! ACP 只统一了消息信封与基本会话流程；命令列表、工具调用结构、权限模式名、思考等级选项、
//! 错误码与启动参数这些细节各家不同。`session.rs` / `errors.rs` 只调用本模块的统一接口，
//! 不在各处散落按 CLI 分支的补丁。新增一个 Agent 时实现一份 `AcpDialect`
//! （trait 的默认方法即 ACP 标准行为），只覆盖确有差异的行为。

use serde::{Deserialize, Serialize};
use serde_json::{Map, Value, json};

use crate::config::CliKind;

const DEFAULT_BYPASS_MODE_IDS: &[&str] = &["bypasspermissions", "bypass", "fullaccess", "build"];

/// `error.data` 的结构化字段规则：字段路径 + 候选取值（忽略大小写，数字按十进制字符串比较）。
pub type FieldRule = (&'static [&'static str], &'static [&'static str]);

/// 单个 CLI 的错误适配规则：该 Agent 特有的额度/配额耗尽特征。
#[derive(Clone, Copy, Default)]
pub struct ErrorRules {
    /// 结构化字段规则（`error.data` 内）。
    pub quota_fields: &'static [FieldRule],
    /// 消息关键词（忽略大小写）。
    pub quota_keywords: &'static [&'static str],
}

/// 方言在会话上跨调用保留的配置记忆：独立于 Agent 返回的配置项对象存放，
/// 不写进 `configOptions`（避免内部状态泄漏到快照 / SSE / 磁盘 meta），
/// 由 `PersistedSessionMeta` 与 `Live` 持有。
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct DialectConfigMemory {
    /// 收窄前 `thought_level` 的完整选项：模型切换只改 `currentValue`（或切到没有
    /// `effortOptions` 的模型）时，用来从原始集合重算 / 恢复完整菜单。
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub thought_level_original: Option<Vec<Value>>,
}

impl DialectConfigMemory {
    pub fn is_empty(&self) -> bool {
        self.thought_level_original.is_none()
    }
}

/// 清空配置记忆：Agent 重新下发完整 `configOptions` 时调用，让方言按新选项重新记录原始集合。
pub fn reset_config_memory(memory: &mut DialectConfigMemory) {
    *memory = DialectConfigMemory::default();
}

/// 单个 CLI 的方言。默认实现是「按 ACP 标准原样透传」，只有确知差异才覆盖。
pub trait AcpDialect: Sync {
    /// 未显式配置启动命令时，按 CLI 预设补齐的 ACP 参数。
    fn preset_args(&self) -> &'static [&'static str] {
        &[]
    }
    /// 命令列表里应隐藏的斜杠命令（会在 Agent 内部切换会话/改状态，破坏框架的会话绑定）。
    fn withheld_commands(&self) -> &'static [&'static str] {
        &[]
    }
    /// 免询问权限模式的候选 id（按优先级，忽略大小写匹配）。
    fn bypass_mode_ids(&self) -> &'static [&'static str] {
        DEFAULT_BYPASS_MODE_IDS
    }
    /// 归一化 `tool_call` / `tool_call_update` 的 update 体；`None` 表示无需改动（避免无谓拷贝）。
    fn normalize_tool_update(&self, _update: &Value) -> Option<Value> {
        None
    }
    /// 工具调用的真实工具名：`title` 里只放调用输入时，由方言从扩展字段取出。
    fn tool_name(&self, _update: &Value) -> Option<String> {
        None
    }
    /// 命令类别：`Some("skill")` 表示该命令是技能而非内置命令。
    fn command_kind(&self, _command: &Value) -> Option<&'static str> {
        None
    }
    /// 按方言收窄/补全会话 `configOptions`（例如按当前模型收窄思考等级选项）。
    /// 跨调用需要的原始选项等状态放在 `memory` 里，不要写回配置项对象。
    fn adjust_config_options(&self, _options: &mut Vec<Value>, _memory: &mut DialectConfigMemory) {}
    /// 该 CLI 特有的错误识别规则（通用模型/服务商规则在 `errors.rs` 里统一兜底）。
    fn error_rules(&self) -> ErrorRules {
        ErrorRules::default()
    }
}

/// 未单独登记的 CLI：完全走 trait 默认实现（ACP 标准行为）。
struct StandardDialect;

impl AcpDialect for StandardDialect {}

/// OpenCode：免询问模式用 `build`（走默认候选顺序），启动参数预设 `acp`。
struct OpencodeDialect;

impl AcpDialect for OpencodeDialect {
    fn preset_args(&self) -> &'static [&'static str] {
        &["acp"]
    }
}

// ---- CodeBuddy ----

const CB_TOOL_NAME_KEY: &str = "codebuddy.ai/toolName";
const CB_RAW_RESPONSE_KEY: &str = "codebuddy.ai/rawResponse";

/// 会切换 CodeBuddy 内部会话的斜杠命令：隐藏，避免框架的会话 ID 与真实会话脱节。
const CODEBUDDY_WITHHELD_COMMANDS: &[&str] = &["clear", "new", "fork", "branch"];

/// CodeBuddy 的 Bypass Permissions 遇到危险命令仍会询问，Full Access 才完全不问；
/// 因此免询问模式优先选 fullAccess。
const CODEBUDDY_BYPASS_MODE_IDS: &[&str] = &["fullaccess", "bypasspermissions", "bypass"];

/// CodeBuddy 的额度耗尽：data.category = "quota"，data.code = 6004。
const CODEBUDDY_ERROR_RULES: ErrorRules = ErrorRules {
    quota_fields: &[(&["category"], &["quota"]), (&["code"], &["6004"])],
    quota_keywords: &[],
};

struct CodeBuddyDialect;

impl AcpDialect for CodeBuddyDialect {
    fn preset_args(&self) -> &'static [&'static str] {
        &["--acp"]
    }

    fn withheld_commands(&self) -> &'static [&'static str] {
        CODEBUDDY_WITHHELD_COMMANDS
    }

    fn bypass_mode_ids(&self) -> &'static [&'static str] {
        CODEBUDDY_BYPASS_MODE_IDS
    }

    fn normalize_tool_update(&self, update: &Value) -> Option<Value> {
        codebuddy_normalize_tool_update(update)
    }

    fn tool_name(&self, update: &Value) -> Option<String> {
        codebuddy_tool_name(update)
    }

    fn command_kind(&self, command: &Value) -> Option<&'static str> {
        codebuddy_command_kind(command)
    }

    fn adjust_config_options(&self, options: &mut Vec<Value>, memory: &mut DialectConfigMemory) {
        codebuddy_adjust_config_options(options, memory)
    }

    fn error_rules(&self) -> ErrorRules {
        CODEBUDDY_ERROR_RULES
    }
}

static STANDARD_DIALECT: StandardDialect = StandardDialect;
static OPENCODE_DIALECT: OpencodeDialect = OpencodeDialect;
static CODEBUDDY_DIALECT: CodeBuddyDialect = CodeBuddyDialect;

/// 取 CLI 对应的方言；未单独登记的 CLI 走 ACP 标准默认行为。
pub fn for_cli(cli: CliKind) -> &'static dyn AcpDialect {
    match cli {
        CliKind::Codebuddy => &CODEBUDDY_DIALECT,
        CliKind::Opencode => &OPENCODE_DIALECT,
        CliKind::Pi => &STANDARD_DIALECT,
    }
}

/// 过滤隐藏命令并补上方言字段（技能命令标记 `kind: "skill"`）。
pub fn normalize_commands(cli: CliKind, commands: Vec<Value>) -> Vec<Value> {
    let dialect = for_cli(cli);
    commands
        .into_iter()
        .filter_map(|mut command| {
            let name = command
                .get("name")
                .and_then(Value::as_str)
                .unwrap_or("")
                .to_ascii_lowercase();
            let name = name.trim_start_matches('/');
            if dialect.withheld_commands().iter().any(|w| *w == name) {
                return None;
            }
            if let Some(kind) = dialect.command_kind(&command)
                && let Some(obj) = command.as_object_mut()
            {
                obj.insert("kind".to_string(), json!(kind));
            }
            Some(command)
        })
        .collect()
}

/// 按 CLI 方言收窄/补全会话 `configOptions`（跨调用的原始选项状态记在 `memory` 里）。
pub fn adjust_config_options(
    cli: CliKind,
    options: &mut Vec<Value>,
    memory: &mut DialectConfigMemory,
) {
    for_cli(cli).adjust_config_options(options, memory);
}

/// 按 CLI 方言归一化 `tool_call` / `tool_call_update` 的 update 体；`None` 表示无需改动。
pub fn normalize_tool_update(cli: CliKind, update: &Value) -> Option<Value> {
    for_cli(cli).normalize_tool_update(update)
}

/// 按 CLI 方言取工具调用的真实工具名。
pub fn tool_name(cli: CliKind, update: &Value) -> Option<String> {
    for_cli(cli).tool_name(update)
}

/// 按方言优先级列出 `modes` 里可选的免询问权限模式 id（调用方负责先排除思考等级列表）。
pub fn bypass_mode_candidates(cli: CliKind, modes: &[Value]) -> Vec<String> {
    let ids = for_cli(cli).bypass_mode_ids();
    ids.iter()
        .filter_map(|want| {
            modes.iter().find_map(|mode| {
                let id = mode.get("id").and_then(Value::as_str)?;
                id.eq_ignore_ascii_case(want).then(|| id.to_string())
            })
        })
        .collect()
}

/// 按方言优先级从 `modes` 里选免询问权限模式的 id（取第一个候选）。
pub fn pick_bypass_mode(cli: CliKind, modes: &[Value]) -> Option<String> {
    bypass_mode_candidates(cli, modes).into_iter().next()
}

fn codebuddy_meta<'a>(update: &'a Value, key: &str) -> Option<&'a Value> {
    update.get("_meta").and_then(|meta| meta.get(key))
}

fn codebuddy_tool_name(update: &Value) -> Option<String> {
    codebuddy_meta(update, CB_TOOL_NAME_KEY)
        .and_then(Value::as_str)
        .map(str::trim)
        .filter(|name| !name.is_empty())
        .map(str::to_string)
}

fn codebuddy_command_kind(command: &Value) -> Option<&'static str> {
    let kind = command
        .get("_meta")
        .and_then(|meta| meta.get("type"))
        .and_then(Value::as_str)?;
    (kind == "skill").then_some("skill")
}

/// CodeBuddy 的 Bash 结果：`rawOutput` 是一整段文本
/// `Stdout: …\nStderr: …\nExit Code: N\nSignal: …`，退出码另在 `_meta` 里。
struct CodeBuddyBashOutput {
    stdout: String,
    stderr: String,
    exit_code: i64,
}

const SHELL_STDOUT: &str = "Stdout: ";
const SHELL_STDERR: &str = "\nStderr: ";
const SHELL_TAIL: &str = "\nExit Code: ";
const SHELL_EMPTY: &str = "(empty)";

fn codebuddy_shell_stream(text: &str) -> String {
    let trimmed = text.trim_end();
    if trimmed == SHELL_EMPTY {
        String::new()
    } else {
        trimmed.to_string()
    }
}

fn codebuddy_bash_output(update: &Value) -> Option<CodeBuddyBashOutput> {
    if !codebuddy_meta(update, CB_TOOL_NAME_KEY)?
        .as_str()?
        .eq_ignore_ascii_case("bash")
    {
        return None;
    }
    let exit_code = codebuddy_meta(update, CB_RAW_RESPONSE_KEY)?
        .get("exitCode")?
        .as_i64()?;
    let raw = update.get("rawOutput")?;
    if raw.get("type")?.as_str()? != "text" {
        return None;
    }
    let text = raw.get("text")?.as_str()?;
    let normalized = text.replace("\r\n", "\n");
    let trimmed = normalized.trim_end();
    let tail_start = trimmed.rfind(SHELL_TAIL)?;
    let tail = &trimmed[tail_start + SHELL_TAIL.len()..];
    let mut tail_lines = tail.split('\n');
    let _code = tail_lines.next()?.trim().parse::<i64>().ok()?;
    if !tail_lines.next()?.starts_with("Signal:") {
        return None;
    }
    // 后续可能有附加统计行（如 `Wall Time: 0.2s`），允许忽略；只校验到 Signal 行为止。
    let head = &trimmed[..tail_start];
    let stdout_part = head.strip_prefix(SHELL_STDOUT)?;
    let split = stdout_part.rfind(SHELL_STDERR)?;
    let stdout = codebuddy_shell_stream(&stdout_part[..split]);
    let stderr = codebuddy_shell_stream(&stdout_part[split + SHELL_STDERR.len()..]);
    Some(CodeBuddyBashOutput {
        stdout,
        stderr,
        exit_code,
    })
}

/// CodeBuddy 工具调用 update 的归一化（`None` 表示无需改动）：
/// - 参数还在流式生成时，每条 update 只带最新一段 JSON 文本（`content`）、没有
///   `status`/`rawOutput`：那是输入片段不是输出，剥掉以免被当成工具结果展示；
/// - Bash 调用把整段文本拆成结构化 `{stdout, stderr, exitCode}`，并按退出码改判
///   `failed`（CodeBuddy 无论退出码多少都报 completed），去掉重复的文本 content 块。
fn codebuddy_normalize_tool_update(update: &Value) -> Option<Value> {
    if update.get("status").is_none()
        && update.get("rawOutput").is_none()
        && update.get("content").is_some()
    {
        let mut out = update.clone();
        if let Some(obj) = out.as_object_mut() {
            obj.remove("content");
        }
        return Some(out);
    }
    let bash = codebuddy_bash_output(update)?;
    let mut out = update.clone();
    if let Some(obj) = out.as_object_mut() {
        if bash.exit_code != 0 {
            obj.insert("status".to_string(), json!("failed"));
        }
        let mut raw = Map::new();
        raw.insert("stdout".to_string(), json!(bash.stdout));
        if !bash.stderr.is_empty() {
            raw.insert("stderr".to_string(), json!(bash.stderr));
        }
        raw.insert("exitCode".to_string(), json!(bash.exit_code));
        obj.insert("rawOutput".to_string(), Value::Object(raw));
        if let Some(blocks) = update.get("content").and_then(Value::as_array) {
            // 去掉重复的文本块（CodeBuddy 有的版本把工具描述/输出也塞进文本块），只留 diff 等结构性块。
            let kept: Vec<Value> = blocks
                .iter()
                .filter(|block| {
                    let ty = block.get("type").and_then(Value::as_str);
                    if ty == Some("text") {
                        return false;
                    }
                    !(ty == Some("content")
                        && block
                            .get("content")
                            .and_then(|inner| inner.get("type"))
                            .and_then(Value::as_str)
                            == Some("text"))
                })
                .cloned()
                .collect();
            obj.insert("content".to_string(), Value::Array(kept));
        }
    }
    Some(out)
}

/// 当前模型允许的思考等级（模型项 `_meta.effortOptions`）；模型项缺失或没有该字段时返回 None。
fn codebuddy_allowed_efforts(options: &[Value]) -> Option<Vec<String>> {
    let model_opt = options.iter().find(|opt| {
        let id = opt.get("id").and_then(Value::as_str).unwrap_or("");
        let category = opt.get("category").and_then(Value::as_str).unwrap_or("");
        id.eq_ignore_ascii_case("model") || category.eq_ignore_ascii_case("model")
    })?;
    let current = model_opt.get("currentValue").and_then(Value::as_str)?;
    let item = model_opt
        .get("options")
        .and_then(Value::as_array)?
        .iter()
        .find(|item| item.get("value").and_then(Value::as_str) == Some(current))?;
    let efforts = item
        .get("_meta")
        .and_then(|meta| meta.get("effortOptions"))
        .and_then(Value::as_array)?;
    Some(
        efforts
            .iter()
            .filter_map(|effort| {
                effort
                    .get("value")
                    .and_then(Value::as_str)
                    .map(str::to_string)
            })
            .collect(),
    )
}

/// CodeBuddy 的思考等级菜单来自 `thought_level` 配置项，但不同模型支持的档位不同
/// （见模型项的 `_meta.effortOptions`）。这里按当前模型收窄菜单，并保留当前值与
/// `enabled`（使用模型默认档位）。每次都从 `memory` 里记住的原始选项集合重算：
/// 切到没有 `effortOptions` 的模型时恢复完整菜单，切模型只改 `currentValue` 时也能重算。
fn codebuddy_adjust_config_options(options: &mut Vec<Value>, memory: &mut DialectConfigMemory) {
    let Some(option_index) = options.iter().position(|opt| {
        let id = opt.get("id").and_then(Value::as_str).unwrap_or("");
        let category = opt.get("category").and_then(Value::as_str).unwrap_or("");
        id.eq_ignore_ascii_case("thought_level") || category.eq_ignore_ascii_case("thought_level")
    }) else {
        return;
    };
    let source = if let Some(stored) = memory.thought_level_original.clone() {
        stored
    } else {
        let Some(list) = options[option_index]
            .get("options")
            .and_then(Value::as_array)
            .cloned()
        else {
            return;
        };
        memory.thought_level_original = Some(list.clone());
        list
    };
    let current = options[option_index]
        .get("currentValue")
        .and_then(Value::as_str)
        .unwrap_or("")
        .to_string();
    let target: Vec<Value> = match codebuddy_allowed_efforts(options) {
        Some(allowed) if !allowed.is_empty() => source
            .into_iter()
            .filter(|item| {
                let value = item.get("value").and_then(Value::as_str).unwrap_or("");
                allowed.iter().any(|effort| effort == value)
                    || value.eq_ignore_ascii_case("enabled")
                    || value == current
            })
            .collect(),
        // 模型没有 effortOptions：恢复完整选项（撤销上一个模型的收窄）。
        _ => source,
    };
    if !target.is_empty() {
        options[option_index]["options"] = Value::Array(target);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn codebuddy_bash_update(text: &str, exit_code: i64, status: &str) -> Value {
        json!({
            "sessionUpdate": "tool_call_update",
            "toolCallId": "t1",
            "status": status,
            "title": "`npm test`",
            "rawOutput": { "type": "text", "text": text },
            "content": [
                { "type": "content", "content": { "type": "text", "text": text } },
                { "type": "diff", "path": "src/a.rs" }
            ],
            "_meta": {
                "codebuddy.ai/toolName": "Bash",
                "codebuddy.ai/rawResponse": { "exitCode": exit_code }
            }
        })
    }

    #[test]
    fn codebuddy_hides_session_switching_commands_and_marks_skills() {
        let commands = vec![
            json!({"name": "clear", "description": "clear"}),
            json!({"name": "new", "description": "new"}),
            json!({"name": "fork", "description": "fork"}),
            json!({"name": "branch", "description": "branch"}),
            json!({"name": "model", "description": "switch model"}),
            json!({"name": "skill:review", "description": "code review", "_meta": {"type": "skill"}}),
        ];
        let out = normalize_commands(CliKind::Codebuddy, commands);
        let names: Vec<&str> = out
            .iter()
            .filter_map(|c| c.get("name").and_then(Value::as_str))
            .collect();
        assert_eq!(names, vec!["model", "skill:review"]);
        assert!(out[0].get("kind").is_none());
        assert_eq!(out[1]["kind"], "skill");
        // 其他 CLI 不过滤、不加标记。
        let pi_out = normalize_commands(
            CliKind::Pi,
            vec![json!({"name": "clear", "description": "clear"})],
        );
        assert_eq!(pi_out.len(), 1);
        assert!(pi_out[0].get("kind").is_none());
    }

    #[test]
    fn codebuddy_bash_result_is_structured_and_failed_on_nonzero_exit() {
        let ok = codebuddy_bash_update(
            "Stdout: 3 passed\r\nStderr: (empty)\nExit Code: 0\nSignal: (none)\nWall Time: 0.2s",
            0,
            "completed",
        );
        let out = codebuddy_normalize_tool_update(&ok).expect("bash update is normalized");
        assert_eq!(out["status"], "completed");
        assert_eq!(out["rawOutput"]["stdout"], "3 passed");
        assert!(out["rawOutput"].get("stderr").is_none());
        assert_eq!(out["rawOutput"]["exitCode"], 0);
        assert_eq!(out["content"].as_array().unwrap().len(), 1);
        assert_eq!(out["content"][0]["type"], "diff");

        let failed = codebuddy_bash_update(
            "Stdout: (empty)\nStderr: error: no such file\nExit Code: 2\nSignal: (none)\nWall Time: 0.3s",
            2,
            "completed",
        );
        let out = codebuddy_normalize_tool_update(&failed).expect("bash update is normalized");
        assert_eq!(out["status"], "failed");
        assert_eq!(out["rawOutput"]["stdout"], "");
        assert_eq!(out["rawOutput"]["stderr"], "error: no such file");
        assert_eq!(out["rawOutput"]["exitCode"], 2);

        // 解析不了的原样保留（返回 None，由调用方使用原始 update）。
        // 实测 2.192.0：空输出 + 非 0 退出码 + Signal/Wall Time 尾行。
        let exit3 = codebuddy_bash_update(
            "Stdout: (empty)\nStderr: (empty)\nExit Code: 3\nSignal: (none)\nWall Time: 0.2s",
            3,
            "completed",
        );
        let out = codebuddy_normalize_tool_update(&exit3).expect("wall time tail tolerated");
        assert_eq!(out["status"], "failed");
        assert_eq!(out["rawOutput"]["stdout"], "");
        assert_eq!(out["rawOutput"]["exitCode"], 3);

        let malformed = codebuddy_bash_update("weird output", 0, "completed");
        assert!(codebuddy_normalize_tool_update(&malformed).is_none());
        // 其他 CLI 一律不改。
        assert!(normalize_tool_update(CliKind::Pi, &ok).is_none());
    }

    #[test]
    fn codebuddy_streaming_arguments_are_stripped() {
        let streaming = json!({
            "sessionUpdate": "tool_call_update",
            "toolCallId": "t1",
            "content": [{ "type": "content", "content": { "type": "text", "text": "{\"command\":" } }]
        });
        let out = codebuddy_normalize_tool_update(&streaming).expect("streaming update stripped");
        assert!(out.get("content").is_none());
        // 其他 CLI 原样透传。
        assert!(normalize_tool_update(CliKind::Pi, &streaming).is_none());
    }

    #[test]
    fn codebuddy_tool_name_comes_from_meta() {
        let update = json!({
            "title": "`ls -la`",
            "_meta": { "codebuddy.ai/toolName": "Bash" }
        });
        assert_eq!(codebuddy_tool_name(&update).as_deref(), Some("Bash"));
        assert_eq!(codebuddy_tool_name(&json!({"title": "x"})), None);
    }

    #[test]
    fn codebuddy_prefers_full_access_over_bypass_permissions() {
        let both = vec![
            json!({"id": "bypassPermissions"}),
            json!({"id": "fullAccess"}),
        ];
        assert_eq!(
            pick_bypass_mode(CliKind::Codebuddy, &both).as_deref(),
            Some("fullAccess")
        );
        // 候选按优先级列出：主选失败时调用方可依次回退。
        assert_eq!(
            bypass_mode_candidates(CliKind::Codebuddy, &both),
            vec!["fullAccess".to_string(), "bypassPermissions".to_string()]
        );
        let only_bypass = vec![json!({"id": "bypassPermissions"})];
        assert_eq!(
            pick_bypass_mode(CliKind::Codebuddy, &only_bypass).as_deref(),
            Some("bypassPermissions")
        );
        // 默认方言顺序不变。
        let default_both = vec![
            json!({"id": "fullAccess"}),
            json!({"id": "bypassPermissions"}),
        ];
        assert_eq!(
            pick_bypass_mode(CliKind::Opencode, &default_both).as_deref(),
            Some("bypassPermissions")
        );
    }

    #[test]
    fn codebuddy_narrows_thinking_levels_by_model_effort_options() {
        let mut options = vec![
            json!({
                "id": "model",
                "category": "model",
                "currentValue": "hy4std",
                "options": [
                    {
                        "value": "hy4std",
                        "_meta": { "effortOptions": [{ "value": "high", "name": "High" }] }
                    },
                    {
                        "value": "minimax",
                        "_meta": { "effortOptions": [
                            { "value": "low", "name": "Low" },
                            { "value": "high", "name": "High" }
                        ] }
                    },
                    { "value": "plain" }
                ]
            }),
            json!({
                "id": "thought_level",
                "category": "thought_level",
                "currentValue": "enabled",
                "options": [
                    {"value": "low", "name": "Low"},
                    {"value": "high", "name": "High"},
                    {"value": "max", "name": "Max"},
                    {"value": "enabled", "name": "On (default)"}
                ]
            }),
        ];
        let mut memory = DialectConfigMemory::default();
        let values = |options: &Vec<Value>| -> Vec<String> {
            options[1]["options"]
                .as_array()
                .unwrap()
                .iter()
                .filter_map(|o| o.get("value").and_then(Value::as_str))
                .map(str::to_string)
                .collect()
        };
        codebuddy_adjust_config_options(&mut options, &mut memory);
        assert_eq!(values(&options), vec!["high", "enabled"]);
        // 原始选项记在会话记忆里，不污染配置项对象（不会随快照 / SSE / meta 泄漏）。
        assert!(options[1].get("_meta").is_none());
        assert!(memory.thought_level_original.is_some());

        // 只改 currentValue（Agent 没有重发完整选项，如 set_config_option 响应缺 configOptions）
        // 也要能从记住的原始集合重算、放宽菜单。
        options[0]["currentValue"] = json!("minimax");
        codebuddy_adjust_config_options(&mut options, &mut memory);
        assert_eq!(values(&options), vec!["low", "high", "enabled"]);

        // 切到没有 effortOptions 的模型：恢复完整选项，不能停在旧模型的收窄集合。
        options[0]["currentValue"] = json!("plain");
        codebuddy_adjust_config_options(&mut options, &mut memory);
        assert_eq!(values(&options), vec!["low", "high", "max", "enabled"]);

        // 再次收窄回单档模型也不卡在旧集合上。
        options[0]["currentValue"] = json!("hy4std");
        codebuddy_adjust_config_options(&mut options, &mut memory);
        assert_eq!(values(&options), vec!["high", "enabled"]);

        // Agent 重新下发完整选项时先清空记忆（reset_config_memory），再按新选项重新记录。
        reset_config_memory(&mut memory);
        options[1] = json!({
            "id": "thought_level",
            "category": "thought_level",
            "currentValue": "enabled",
            "options": [
                {"value": "low", "name": "Low"},
                {"value": "high", "name": "High"},
                {"value": "max", "name": "Max"},
                {"value": "enabled", "name": "On (default)"}
            ]
        });
        options[0]["currentValue"] = json!("minimax");
        codebuddy_adjust_config_options(&mut options, &mut memory);
        assert_eq!(values(&options), vec!["low", "high", "enabled"]);

        // 模型没有 effortOptions 时不收窄。
        let mut plain = vec![
            json!({"id": "model", "category": "model", "currentValue": "m", "options": [{"value": "m"}]}),
            json!({"id": "thought_level", "category": "thought_level", "currentValue": "low",
                   "options": [{"value": "low"}, {"value": "high"}]}),
        ];
        let mut plain_memory = DialectConfigMemory::default();
        codebuddy_adjust_config_options(&mut plain, &mut plain_memory);
        assert_eq!(plain[1]["options"].as_array().unwrap().len(), 2);
    }

    #[test]
    fn codebuddy_registers_error_rules_and_launch_args() {
        assert!(
            !for_cli(CliKind::Codebuddy)
                .error_rules()
                .quota_fields
                .is_empty()
        );
        assert!(for_cli(CliKind::Pi).error_rules().quota_fields.is_empty());
        assert_eq!(for_cli(CliKind::Codebuddy).preset_args(), &["--acp"]);
        assert_eq!(for_cli(CliKind::Opencode).preset_args(), &["acp"]);
        assert!(for_cli(CliKind::Pi).preset_args().is_empty());
    }
}
