//! 列出各 CLI 支持的模型，供设置面板与会话弹层下拉选择。
//!
//! 优先走 ACP：启动该角色的 ACP agent（`initialize` + `session/new`），从返回的
//! `configOptions`（`category=model` 的 select，pi-acp / opencode 等）或
//! `models.availableModels`（codebuddy）读取模型列表，不调用模型、不消耗额度。
//!
//! ACP 探测失败时才回退到旧 CLI 解析：
//! - pi：`pi --list-models`（不是 ACP 适配器命令，固定用 PATH 里的 `pi`）；
//! - codebuddy：`--help` 中 `Currently supported: (...)`；
//! - opencode：`opencode models` 一行一个 `provider/model`。
//!
//! 缓存按 CLI 持久化到设置库（`model_lists` 表）：后端启动后先读旧缓存展示，
//! 再在后台刷新当前配置用到的 CLI；服务持续运行时每天本地 07:00 后台刷新一次。
//! 刷新成功会通过进程内广播推给 `/api/models/events`，前端据此自动更新界面。
//! 没有缓存或缓存早于最近一次 07:00 时，读取接口也会顺手在后台补拉一次。

use crate::agent::command;
use crate::config::{AgentConfig, CliKind};
use crate::store::SettingsStore;
use anyhow::{Context, Result, bail};
use chrono::{DateTime, Local, TimeZone};
use serde::{Deserialize, Serialize};
use std::collections::{HashMap, HashSet};
use std::sync::{LazyLock, Mutex};
use std::time::Duration;
use tokio::sync::broadcast;

/// 单个可选项：`id` 是写进配置 / 传给 `--model` 的值，其余字段仅作展示。
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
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

/// 推给前端的完整快照：某个 CLI 的模型列表与刷新时间。
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct ModelListSnapshot {
    pub cli: CliKind,
    pub models: Vec<ModelInfo>,
    /// 本地时间 `YYYY-MM-DD HH:MM`，界面提示用。
    pub fetched_at: String,
    /// 上次成功刷新的毫秒时间戳，用于判断缓存是否早于每日刷新边界。
    pub updated_at: i64,
}

#[derive(Debug, Clone)]
struct CacheEntry {
    models: Vec<ModelInfo>,
    fetched_at: String,
    updated_at: i64,
}

const LIST_TIMEOUT: Duration = Duration::from_secs(20);
/// 每日自动刷新时刻（本地时间）。
const DAILY_REFRESH_HOUR: u32 = 7;

static CATALOG: LazyLock<Mutex<HashMap<CliKind, CacheEntry>>> =
    LazyLock::new(|| Mutex::new(HashMap::new()));
static STORE: LazyLock<Mutex<Option<SettingsStore>>> = LazyLock::new(|| Mutex::new(None));
static UPDATES: LazyLock<broadcast::Sender<ModelListSnapshot>> =
    LazyLock::new(|| broadcast::channel(64).0);
/// 后台刷新在途的 CLI，避免重复请求同时拉同一个 CLI。
static BG_PENDING: LazyLock<Mutex<HashSet<CliKind>>> = LazyLock::new(|| Mutex::new(HashSet::new()));
/// 串行化实际的 ACP/CLI 探测：并发探测只会互相抢子进程，没有必要。
static REFRESH_GATE: LazyLock<tokio::sync::Mutex<()>> =
    LazyLock::new(|| tokio::sync::Mutex::new(()));

/// 后端启动时调用：绑定设置库并载入上次持久化的模型列表缓存。
pub fn init(store: SettingsStore) {
    if let Ok(mut slot) = STORE.lock() {
        *slot = Some(store.clone());
    }
    match store.load_model_lists() {
        Ok(rows) => {
            let mut loaded = 0usize;
            if let Ok(mut catalog) = CATALOG.lock() {
                for row in rows {
                    let Some(cli) = CliKind::parse(&row.cli) else {
                        continue;
                    };
                    match serde_json::from_str::<Vec<ModelInfo>>(&row.models) {
                        Ok(models) => {
                            catalog.insert(
                                cli,
                                CacheEntry {
                                    models,
                                    fetched_at: row.fetched_at,
                                    updated_at: row.updated_at,
                                },
                            );
                            loaded += 1;
                        }
                        Err(err) => {
                            eprintln!("[模型列表] 读取 {} 持久化缓存失败：{err}", row.cli);
                        }
                    }
                }
            }
            println!("[模型列表] 已载入 {loaded} 份持久化缓存");
        }
        Err(err) => eprintln!("[模型列表] 读取持久化缓存失败：{err:#}"),
    }
}

/// 当前缓存快照（按 CLI 排序），SSE 建立连接时整体下发一次。
pub fn catalog_snapshot() -> Vec<ModelListSnapshot> {
    let Ok(catalog) = CATALOG.lock() else {
        return Vec::new();
    };
    let mut items: Vec<ModelListSnapshot> = catalog
        .iter()
        .map(|(cli, entry)| ModelListSnapshot {
            cli: *cli,
            models: entry.models.clone(),
            fetched_at: entry.fetched_at.clone(),
            updated_at: entry.updated_at,
        })
        .collect();
    items.sort_by(|a, b| a.cli.as_str().cmp(b.cli.as_str()));
    items
}

pub fn subscribe_model_updates() -> broadcast::Receiver<ModelListSnapshot> {
    UPDATES.subscribe()
}

/// 距离下一次本地 07:00 的时间（至少 1 秒，避免时钟微小偏差导致忙等）。
pub fn wait_until_next_daily_refresh() -> Duration {
    let now = Local::now();
    (next_daily_refresh(now) - now)
        .to_std()
        .unwrap_or_else(|_| Duration::from_secs(60))
        .max(Duration::from_secs(1))
}

/// 给定时刻之后的下一个本地 07:00。
fn next_daily_refresh(now: DateTime<Local>) -> DateTime<Local> {
    let today = now.date_naive();
    for offset in 0..=2 {
        let date = today + chrono::Duration::days(offset);
        if let Some(naive) = date.and_hms_opt(DAILY_REFRESH_HOUR, 0, 0)
            && let Some(at) = Local.from_local_datetime(&naive).earliest()
            && at > now
        {
            return at;
        }
    }
    now + chrono::Duration::hours(24)
}

/// 最近一次已经过去的本地 07:00。
fn latest_daily_boundary(now: DateTime<Local>) -> DateTime<Local> {
    let today = now.date_naive();
    for offset in [0, -1, -2] {
        let date = today + chrono::Duration::days(offset);
        if let Some(naive) = date.and_hms_opt(DAILY_REFRESH_HOUR, 0, 0)
            && let Some(at) = Local.from_local_datetime(&naive).earliest()
            && at <= now
        {
            return at;
        }
    }
    now - chrono::Duration::hours(24)
}

fn cache_is_stale(updated_at_ms: i64, now: DateTime<Local>) -> bool {
    updated_at_ms < latest_daily_boundary(now).timestamp_millis()
}

fn catalog_entry(cli: CliKind) -> Option<CacheEntry> {
    CATALOG.lock().ok()?.get(&cli).cloned()
}

/// 通过 ACP 探测模型列表；ACP 不可用或不返回模型时回退到旧 CLI 列表命令。
/// `force=true` 跳过缓存重新探测；`false` 时优先返回缓存，没有缓存或缓存过期
/// 则立即返回旧缓存（或空列表）并在后台补拉，完成后通过 SSE 更新界面。
pub async fn list_models(cli: CliKind, agent: &AgentConfig, force: bool) -> Result<Vec<ModelInfo>> {
    if force {
        return refresh_model_list(cli, agent, true).await;
    }
    match catalog_entry(cli) {
        Some(entry) => {
            if cache_is_stale(entry.updated_at, Local::now()) {
                spawn_background_refresh(cli, agent.clone());
            }
            Ok(entry.models)
        }
        None => {
            spawn_background_refresh(cli, agent.clone());
            Ok(Vec::new())
        }
    }
}

/// 后台强制刷新某个 CLI 的模型列表；同一个 CLI 同时只会有一个后台刷新在跑。
pub fn spawn_background_refresh(cli: CliKind, agent: AgentConfig) {
    let Ok(mut pending) = BG_PENDING.lock() else {
        return;
    };
    if !pending.insert(cli) {
        return;
    }
    drop(pending);
    tokio::spawn(async move {
        match refresh_model_list(cli, &agent, true).await {
            Ok(models) => {
                println!(
                    "[模型列表] 后台刷新 {} 完成：{} 个模型",
                    cli.label(),
                    models.len()
                );
            }
            Err(err) => eprintln!("[模型列表] 后台刷新 {} 失败：{err:#}", cli.label()),
        }
        if let Ok(mut pending) = BG_PENDING.lock() {
            pending.remove(&cli);
        }
    });
}

/// 只在没有缓存或缓存早于最近一次 07:00 时后台补拉（配置变更后调用）。
pub fn spawn_background_refresh_if_stale(cli: CliKind, agent: AgentConfig) {
    let stale = match catalog_entry(cli) {
        Some(entry) => cache_is_stale(entry.updated_at, Local::now()),
        None => true,
    };
    if stale {
        spawn_background_refresh(cli, agent);
    }
}

/// 强制探测并落库/广播。并发调用通过全局异步锁串行化，避免多个 CLI 探测互相抢进程。
pub async fn refresh_model_list(
    cli: CliKind,
    agent: &AgentConfig,
    force: bool,
) -> Result<Vec<ModelInfo>> {
    let _gate = REFRESH_GATE.lock().await;
    if !force && let Some(entry) = catalog_entry(cli) {
        return Ok(entry.models);
    }
    let models = probe_models(cli, agent).await?;
    let now = Local::now();
    let updated_at = now.timestamp_millis();
    let fetched_at = now.format("%Y-%m-%d %H:%M").to_string();
    let models_json = serde_json::to_string(&models)?;
    let store = STORE.lock().ok().and_then(|slot| slot.clone());
    if let Some(store) = store
        && let Err(err) = store.save_model_list(cli, &models_json, &fetched_at, updated_at)
    {
        eprintln!("[模型列表] 保存 {} 缓存失败：{err:#}", cli.label());
    }
    if let Ok(mut catalog) = CATALOG.lock() {
        catalog.insert(
            cli,
            CacheEntry {
                models: models.clone(),
                fetched_at: fetched_at.clone(),
                updated_at,
            },
        );
    }
    let _ = UPDATES.send(ModelListSnapshot {
        cli,
        models: models.clone(),
        fetched_at,
        updated_at,
    });
    Ok(models)
}

async fn probe_models(cli: CliKind, agent: &AgentConfig) -> Result<Vec<ModelInfo>> {
    let cwd = std::env::current_dir().unwrap_or_default();
    let mut models = match crate::acp::probe_acp_models(agent, cli, &cwd).await {
        Ok(options) if !options.is_empty() => options.into_iter().map(model_from_acp).collect(),
        Ok(_) => list_cli_models(cli, agent).await?,
        Err(acp_err) => match list_cli_models(cli, agent).await {
            Ok(models) if !models.is_empty() => {
                eprintln!("[models] ACP 模型列表失败，回退 CLI 解析：{acp_err:#}");
                models
            }
            Ok(_) => return Err(acp_err),
            Err(cli_err) => bail!("{acp_err:#}；回退 CLI 解析也失败：{cli_err:#}"),
        },
    };
    if models.is_empty() {
        bail!(
            "{} 未解析到任何模型（ACP 与会话输出格式可能已变化）",
            cli.label()
        );
    }
    models.sort_by(|a, b| a.id.cmp(&b.id));
    Ok(models)
}

fn model_from_acp(option: crate::acp::AcpModelOption) -> ModelInfo {
    let provider = option
        .id
        .split_once('/')
        .map(|(provider, _)| provider.to_string());
    ModelInfo {
        id: option.id,
        provider,
        context: option.context,
        thinking: option.thinking,
        images: option.images,
    }
}

/// 旧 CLI 列表命令的兜底实现：仅当 ACP 探测失败时调用。
/// pi 的 ACP 命令可能是 `node pi-acp` 适配器，不能把 `--list-models` 喂给它，
/// 因此这里固定用 PATH 里的 `pi`。
async fn list_cli_models(cli: CliKind, agent: &AgentConfig) -> Result<Vec<ModelInfo>> {
    let mut cfg = agent.clone();
    if matches!(cli, CliKind::Pi) {
        cfg.command = None;
    }
    let resolved = command::resolve(&cfg, cli)?;
    let args: Vec<String> = match cli {
        CliKind::Pi => vec!["--list-models".to_string()],
        CliKind::Codebuddy => vec!["--help".to_string()],
        CliKind::Opencode => vec!["models".to_string()],
    };
    let mut cmd = command::build_command(&resolved, &args);
    cmd.stdin(std::process::Stdio::null())
        .stdout(std::process::Stdio::piped())
        .stderr(std::process::Stdio::piped());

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
    let models = match cli {
        CliKind::Pi => parse_pi_models(&text),
        CliKind::Codebuddy => parse_codebuddy_models(&text),
        CliKind::Opencode => parse_opencode_models(&text),
    };
    if models.is_empty() {
        bail!("{} 未解析到任何模型（CLI 输出格式可能已变化）", cli.label());
    }
    Ok(models)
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
    fn maps_acp_model_options_to_model_info() {
        let info = model_from_acp(crate::acp::AcpModelOption {
            id: "shangtang-lite/sensenova-6.8-flash-lite".to_string(),
            context: Some("256K".to_string()),
            thinking: Some(true),
            images: Some(true),
        });
        assert_eq!(info.id, "shangtang-lite/sensenova-6.8-flash-lite");
        assert_eq!(info.provider.as_deref(), Some("shangtang-lite"));
        assert_eq!(info.context.as_deref(), Some("256K"));

        let plain = model_from_acp(crate::acp::AcpModelOption {
            id: "deepseek-v4.1-flash".to_string(),
            context: None,
            thinking: Some(true),
            images: Some(true),
        });
        assert!(plain.provider.is_none());
    }

    #[test]
    fn parsers_return_empty_on_unrecognized_output() {
        assert!(parse_pi_models("total garbage").is_empty());
        assert!(parse_codebuddy_models("no marker here").is_empty());
        assert!(parse_codebuddy_models("Currently supported: ()").is_empty());
        assert!(parse_opencode_models("no slash here").is_empty());
        assert!(parse_opencode_models("/leading-slash").is_empty());
    }
    #[test]
    fn next_daily_refresh_is_today_or_tomorrow_at_seven() {
        let morning = Local
            .with_ymd_and_hms(2026, 12, 31, 6, 30, 0)
            .earliest()
            .expect("合法时间");
        let next = next_daily_refresh(morning);
        assert_eq!(next.date_naive(), morning.date_naive());
        assert_eq!(
            next.time(),
            chrono::NaiveTime::from_hms_opt(7, 0, 0).unwrap()
        );

        let evening = Local
            .with_ymd_and_hms(2026, 12, 31, 8, 0, 0)
            .earliest()
            .expect("合法时间");
        let next = next_daily_refresh(evening);
        assert_eq!((next.date_naive() - evening.date_naive()).num_days(), 1);
        assert_eq!(
            next.time(),
            chrono::NaiveTime::from_hms_opt(7, 0, 0).unwrap()
        );
    }

    #[test]
    fn cache_is_stale_at_daily_boundary() {
        let now = Local
            .with_ymd_and_hms(2026, 12, 31, 9, 0, 0)
            .earliest()
            .expect("合法时间");
        let boundary = latest_daily_boundary(now).timestamp_millis();
        assert!(cache_is_stale(boundary - 1, now));
        assert!(!cache_is_stale(boundary, now));
        assert!(!cache_is_stale(boundary + 1, now));
    }

    #[test]
    fn model_list_snapshot_serializes_camel_case() {
        let snapshot = ModelListSnapshot {
            cli: CliKind::Codebuddy,
            models: vec![ModelInfo {
                id: "deepseek-v4.1-flash".into(),
                provider: None,
                context: Some("1M".into()),
                thinking: Some(true),
                images: Some(true),
            }],
            fetched_at: "2026-12-31 07:00".into(),
            updated_at: 1234,
        };
        let value = serde_json::to_value(&snapshot).unwrap();
        assert_eq!(value["cli"], "codebuddy");
        assert_eq!(value["fetchedAt"], "2026-12-31 07:00");
        assert_eq!(value["updatedAt"], 1234);
        assert_eq!(value["models"][0]["id"], "deepseek-v4.1-flash");
    }
}
