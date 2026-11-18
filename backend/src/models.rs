//! 列出各 CLI 支持的模型，供设置面板下拉选择。
//!
//! - pi：`pi --list-models`，输出对齐的文本表格（provider / model / context / max-out / thinking / images），
//!   `--model` 接受 `provider/model` 格式的标识。
//! - codebuddy：没有专门的列模型子命令，完整列表内嵌在 `--help` 的 `--model` 说明里，
//!   形如 `Currently supported: (hy4-preview, hy3, ...)`，做字符串提取即可。
//! - opencode：`opencode models`，一行一个 `provider/model`（`--model` 认这个格式），
//!   没有上下文长度之类的附加列，只取 ID 与 provider。
//!
//! 结果带 10 分钟内存缓存（模型目录不常变）；`force=true` 时跳过缓存重新执行命令
//! （设置面板的「刷新」按钮），解析失败不缓存，下次请求重试。

use crate::agent::command;
use crate::config::{AgentConfig, CliKind};
use anyhow::{Context, Result, bail};
use serde::Serialize;
use std::sync::{LazyLock, Mutex};
use std::time::{Duration, Instant};

/// 单个可选项：`id` 是写进配置 / 传给 `--model` 的值，其余字段仅作展示。
#[derive(Debug, Clone, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct ModelInfo {
    pub id: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub provider: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub context: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub thinking: Option<bool>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub images: Option<bool>,
}

const CACHE_TTL: Duration = Duration::from_secs(10 * 60);
const LIST_TIMEOUT: Duration = Duration::from_secs(20);

/// 单条目缓存足矣：同一时刻通常只查一种 CLI。
static CACHE: LazyLock<Mutex<Option<(CliKind, Instant, Vec<ModelInfo>)>>> =
    LazyLock::new(|| Mutex::new(None));

/// 按配置里该角色的实际命令解析方式执行列表命令（复用 PATH/npm 回退逻辑）。
/// `force=true` 跳过缓存（用户点「刷新」时），`false` 时命中 10 分钟缓存直接返回。
pub async fn list_models(cli: CliKind, agent: &AgentConfig, force: bool) -> Result<Vec<ModelInfo>> {
    if !force {
        if let Some(hit) = cache_get(cli) {
            return Ok(hit);
        }
    }

    let resolved = command::resolve(agent, cli)?;
    let args: Vec<String> = match cli {
        CliKind::Pi => vec!["--list-models".to_string()],
        CliKind::Codebuddy => vec!["--help".to_string()],
        CliKind::Opencode => vec!["models".to_string()],
    };
    let mut cmd = command::build_command(&resolved, &args);
    cmd.stdin(std::process::Stdio::null())
        .stdout(std::process::Stdio::piped())
        .stderr(std::process::Stdio::null());

    let output = tokio::time::timeout(LIST_TIMEOUT, cmd.output())
        .await
        .context("获取模型列表超时（20 秒）")?
        .with_context(|| format!("启动 {} 失败：{}", cli.label(), resolved.display()))?;

    if !output.status.success() {
        let err = String::from_utf8_lossy(&output.stderr);
        bail!(
            "{} 获取模型列表失败（退出码 {:?}）：{}",
            cli.label(),
            output.status.code(),
            crate::protocol::one_line(err.trim(), 200)
        );
    }
    let text = String::from_utf8_lossy(&output.stdout);

    let mut models = match cli {
        CliKind::Pi => parse_pi_models(&text),
        CliKind::Codebuddy => parse_codebuddy_models(&text),
        CliKind::Opencode => parse_opencode_models(&text),
    };
    if models.is_empty() {
        bail!("{} 未解析到任何模型（CLI 输出格式可能已变化）", cli.label());
    }
    models.sort_by(|a, b| a.id.cmp(&b.id));
    cache_set(cli, &models);
    Ok(models)
}

fn cache_get(cli: CliKind) -> Option<Vec<ModelInfo>> {
    let guard = CACHE.lock().ok()?;
    let (cached_cli, at, models) = guard.as_ref()?;
    if *cached_cli == cli && at.elapsed() < CACHE_TTL {
        return Some(models.clone());
    }
    None
}

fn cache_set(cli: CliKind, models: &[ModelInfo]) {
    if let Ok(mut guard) = CACHE.lock() {
        *guard = Some((cli, Instant::now(), models.to_vec()));
    }
}

/// 解析 `pi --list-models` 表格。跳过 Warning 行与表头；列以空白分隔（各列自身不含空格）。
fn parse_pi_models(text: &str) -> Vec<ModelInfo> {
    let yes_no = |v: &str| v.eq_ignore_ascii_case("yes");
    let mut models = Vec::new();
    for line in text.lines() {
        let line = line.trim();
        if line.is_empty() || line.starts_with("Warning") {
            continue;
        }
        let cols: Vec<&str> = line.split_whitespace().collect();
        if cols.len() < 6 || cols[0].eq_ignore_ascii_case("provider") {
            continue;
        }
        models.push(ModelInfo {
            id: format!("{}/{}", cols[0], cols[1]),
            provider: Some(cols[0].to_string()),
            context: Some(cols[2].to_string()),
            thinking: Some(yes_no(cols[4])),
            images: Some(yes_no(cols[5])),
        });
    }
    models
}

/// 从 `codebuddy --help` 提取 `Currently supported: (a, b, ...)` 里的模型 ID。
fn parse_codebuddy_models(text: &str) -> Vec<ModelInfo> {
    const MARKER: &str = "Currently supported:";
    let Some(start) = text.find(MARKER) else {
        return Vec::new();
    };
    let rest = &text[start + MARKER.len()..];
    let Some(open) = rest.find('(') else {
        return Vec::new();
    };
    let rest = &rest[open + 1..];
    let Some(close) = rest.find(')') else {
        return Vec::new();
    };
    rest[..close]
        .split(',')
        .map(|s| s.trim().to_string())
        .filter(|s| !s.is_empty())
        .map(|id| ModelInfo {
            id,
            provider: None,
            context: None,
            thinking: None,
            images: None,
        })
        .collect()
}

/// 解析 `opencode models`：一行一个 `provider/model`，空行与不带 `/` 的行跳过。
fn parse_opencode_models(text: &str) -> Vec<ModelInfo> {
    let mut models = Vec::new();
    for line in text.lines() {
        let line = line.trim();
        if line.is_empty() {
            continue;
        }
        let Some((provider, model)) = line.split_once('/') else {
            continue;
        };
        let (provider, model) = (provider.trim(), model.trim());
        if provider.is_empty() || model.is_empty() {
            continue;
        }
        models.push(ModelInfo {
            id: format!("{provider}/{model}"),
            provider: Some(provider.to_string()),
            context: None,
            thinking: None,
            images: None,
        });
    }
    models
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_pi_table_and_skips_noise() {
        let text = "\
Warning: No models match pattern \"gemini/gemini-3.7-flash-high\"\n\
\n\
provider    model               context  max-out  thinking  images\n\
amd         DeepSeek-V4-Flash   1M       65.5K    no        no\n\
shangtang   glm-5.2             1M       65.5K    yes       no\n\
garbage line\n";
        let models = parse_pi_models(text);
        assert_eq!(models.len(), 2);
        assert_eq!(models[0].id, "amd/DeepSeek-V4-Flash");
        assert_eq!(models[0].thinking, Some(false));
        assert_eq!(models[1].id, "shangtang/glm-5.2");
        assert_eq!(models[1].context.as_deref(), Some("1M"));
        assert_eq!(models[1].images, Some(false));
    }

    #[test]
    fn parses_codebuddy_help_marker() {
        let text = "\
  --model <model>   Model for the current session. Please provide the model ID. \
Currently supported: (hy4-preview, hy3, glm-5.3, glm-5.2, deepseek-v4.1-flash, custom-local:glm-5.2)\n\
  --resume-create-missing  ...";
        let models = parse_codebuddy_models(text);
        let ids: Vec<&str> = models.iter().map(|m| m.id.as_str()).collect();
        assert_eq!(
            ids,
            vec![
                "hy4-preview",
                "hy3",
                "glm-5.3",
                "glm-5.2",
                "deepseek-v4.1-flash",
                "custom-local:glm-5.2"
            ]
        );
        assert!(models[0].provider.is_none());
    }

    /// `opencode models` 是纯文本清单：一行一个 `provider/model`，夹着空行。
    #[test]
    fn parses_opencode_model_lines() {
        let text = "\
\n\
opencode/deepseek-v4.1-flash-free\n\
\n\
opencode/big-pickle\n\
\n\
anthropic/claude-sonnet-5-5\n";
        let models = parse_opencode_models(text);
        let ids: Vec<&str> = models.iter().map(|m| m.id.as_str()).collect();
        assert_eq!(
            ids,
            vec![
                "opencode/deepseek-v4.1-flash-free",
                "opencode/big-pickle",
                "anthropic/claude-sonnet-5-5"
            ]
        );
        assert_eq!(models[0].provider.as_deref(), Some("opencode"));
    }

    #[test]
    fn parsers_return_empty_on_unrecognized_output() {
        assert!(parse_pi_models("total garbage").is_empty());
        assert!(parse_codebuddy_models("no marker here").is_empty());
        assert!(parse_codebuddy_models("Currently supported: ()").is_empty());
        assert!(parse_opencode_models("no slash here").is_empty());
        assert!(parse_opencode_models("/leading-slash").is_empty());
    }
}
