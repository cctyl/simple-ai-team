//! ACP 错误识别：把各 Agent / 模型返回的错误归一化成结构化失败类别。
//!
//! ACP 只统一了 JSON-RPC 错误信封（`code` / `message` / `data`）与少量协议级错误码
//! （`-32000` 认证、`-32002` 资源不存在、`-32800` 已取消），额度、限流、余额这类
//! 模型/服务商错误没有标准码，只能按各 Agent 自己返回的结构与文案识别。
//! 这里把「协议码」与「各 Agent 适配规则」分层：接入新 Agent / 新模型时只补规则表。

use crate::acp::client::RpcError;
use crate::agent::AgentErrorKind;
use crate::config::CliKind;
use serde_json::Value;

/// `error.data` 的结构化字段规则：字段路径 + 候选取值（忽略大小写，数字按十进制字符串比较）。
type FieldRule = (&'static [&'static str], &'static [&'static str]);

/// 单个 Agent（CLI）的错误适配规则：新增 Agent 时在这里登记它自己的错误特征。
pub struct ErrorAdapter {
    pub cli: CliKind,
    /// 该 Agent 特有的额度/配额耗尽结构化字段。
    pub quota_fields: &'static [FieldRule],
    /// 该 Agent 特有的额度/配额耗尽消息关键词（忽略大小写）。
    pub quota_keywords: &'static [&'static str],
}

const ADAPTERS: &[ErrorAdapter] = &[
    ErrorAdapter {
        cli: CliKind::Codebuddy,
        // codebuddy 的额度耗尽：data.category = "quota"，data.code = 6004。
        quota_fields: &[(&["category"], &["quota"]), (&["code"], &["6004"])],
        quota_keywords: &[],
    },
    ErrorAdapter {
        cli: CliKind::Pi,
        quota_fields: &[],
        quota_keywords: &[],
    },
    ErrorAdapter {
        cli: CliKind::Opencode,
        quota_fields: &[],
        quota_keywords: &[],
    },
];

/// 各家模型/服务商最常见的额度耗尽字段（OpenAI 风格 `error.type` / `error.code` 等），所有 CLI 共用。
const COMMON_QUOTA_FIELDS: &[FieldRule] = &[
    (&["category"], &["quota", "rate_limit", "billing"]),
    (
        &["type"],
        &["insufficient_quota", "rate_limit_error", "billing_error"],
    ),
    (
        &["code"],
        &[
            "insufficient_quota",
            "rate_limit_exceeded",
            "insufficient_balance",
            "quota_exceeded",
        ],
    ),
    (
        &["error", "type"],
        &["insufficient_quota", "rate_limit_error"],
    ),
    (
        &["error", "code"],
        &["insufficient_quota", "rate_limit_exceeded"],
    ),
];

/// 各家模型/服务商最常见的额度耗尽文案（忽略大小写），所有 CLI 共用。
const COMMON_QUOTA_KEYWORDS: &[&str] = &[
    "quota exceeded",
    "insufficient quota",
    "insufficient_quota",
    "exceeded your current quota",
    "quota has been exceeded",
    "usage limit",
    "usage exceeded",
    "exceeded the usage limit",
    "rate limit",
    "rate_limit",
    "too many requests",
    "credit balance is too low",
    "insufficient balance",
    "insufficient_balance",
    "billing",
    "payment required",
    "配额",
    "额度",
    "使用量已超出",
    "频率限制",
    "余额不足",
    "欠费",
    "请求过于频繁",
];

/// 认证失败关键词（有些 Agent 不用 `-32000`，而是普通错误里带 401 文案）。
const AUTH_KEYWORDS: &[&str] = &[
    "authentication required",
    "invalid api key",
    "unauthorized",
    "not authenticated",
    "需要认证",
    "认证失败",
];

/// 把 ACP 错误归一化成失败类别；不认识返回 `None`（按普通失败处理）。
pub fn classify(cli: CliKind, err: &RpcError) -> Option<AgentErrorKind> {
    // 协议码优先：ACP 只把 -32000 定义为认证失败；-32002/-32800 等属于会话/取消，不是模型错误。
    if err.code == Some(-32000) {
        return Some(AgentErrorKind::AuthRequired);
    }
    if is_quota_exhausted(cli, err) {
        return Some(AgentErrorKind::QuotaExhausted);
    }
    if message_contains(&err.message, AUTH_KEYWORDS) {
        return Some(AgentErrorKind::AuthRequired);
    }
    None
}

fn is_quota_exhausted(cli: CliKind, err: &RpcError) -> bool {
    if let Some(adapter) = ADAPTERS.iter().find(|adapter| adapter.cli == cli) {
        if matches_field_rules(err.data.as_ref(), adapter.quota_fields)
            || message_contains(&err.message, adapter.quota_keywords)
        {
            return true;
        }
    }
    if matches_field_rules(err.data.as_ref(), COMMON_QUOTA_FIELDS) {
        return true;
    }
    if message_contains(&err.message, COMMON_QUOTA_KEYWORDS) {
        return true;
    }
    // 有的 Agent 把服务商原文塞在 data.message / data.details 里，也参与关键词匹配。
    data_contains_keywords(err.data.as_ref(), COMMON_QUOTA_KEYWORDS)
}

fn matches_field_rules(data: Option<&Value>, rules: &[FieldRule]) -> bool {
    let Some(data) = data else {
        return false;
    };
    rules.iter().any(|(path, wanted)| {
        let Some(value) = walk_field(data, path) else {
            return false;
        };
        value_matches(value, wanted)
    })
}

fn walk_field<'a>(value: &'a Value, path: &[&str]) -> Option<&'a Value> {
    let mut current = value;
    for key in path {
        current = current.get(*key)?;
    }
    Some(current)
}

fn value_matches(value: &Value, wanted: &[&str]) -> bool {
    match value {
        Value::String(text) => wanted
            .iter()
            .any(|want| text.to_lowercase() == want.to_lowercase()),
        Value::Number(number) => wanted.iter().any(|want| number.to_string() == *want),
        _ => false,
    }
}

fn data_contains_keywords(data: Option<&Value>, keywords: &[&str]) -> bool {
    let Some(data) = data else {
        return false;
    };
    match data {
        Value::String(text) => message_contains(text, keywords),
        Value::Array(items) => items
            .iter()
            .any(|item| data_contains_keywords(Some(item), keywords)),
        Value::Object(map) => map
            .values()
            .any(|item| data_contains_keywords(Some(item), keywords)),
        _ => false,
    }
}

fn message_contains(message: &str, keywords: &[&str]) -> bool {
    if keywords.is_empty() {
        return false;
    }
    let lower = message.to_lowercase();
    keywords
        .iter()
        .any(|keyword| !keyword.is_empty() && lower.contains(&keyword.to_lowercase()))
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    fn rpc_error(code: Option<i64>, message: &str, data: Option<Value>) -> RpcError {
        RpcError {
            code,
            message: message.to_string(),
            data,
        }
    }

    #[test]
    fn codebuddy_quota_payload_is_classified_for_any_cli() {
        let err = rpc_error(
            Some(-32603),
            "Quota exceeded: 429 您的使用量已超出频率限制，将在 2027-01-01 11:38:48 UTC+8 重置",
            Some(json!({
                "category": "quota",
                "code": 6004,
                "details": "429 您的使用量已超出频率限制"
            })),
        );
        assert_eq!(
            classify(CliKind::Codebuddy, &err),
            Some(AgentErrorKind::QuotaExhausted)
        );
        // 同一个错误即使来自其他 CLI，也能靠通用关键词兜底识别。
        assert_eq!(
            classify(CliKind::Pi, &err),
            Some(AgentErrorKind::QuotaExhausted)
        );
        // 只有结构化字段、没有中文文案时，codebuddy 适配规则也能命中。
        let structured_only =
            rpc_error(Some(-32603), "request failed", Some(json!({"code": 6004})));
        assert_eq!(
            classify(CliKind::Codebuddy, &structured_only),
            Some(AgentErrorKind::QuotaExhausted)
        );
    }

    #[test]
    fn common_provider_quota_shapes_are_classified() {
        let openai_shape = rpc_error(
            Some(-32603),
            "request failed",
            Some(json!({"error": {"type": "insufficient_quota", "code": "rate_limit_exceeded"}})),
        );
        assert_eq!(
            classify(CliKind::Opencode, &openai_shape),
            Some(AgentErrorKind::QuotaExhausted)
        );
        let message_only = rpc_error(
            Some(-32603),
            "Rate limit reached for requests, please retry later",
            None,
        );
        assert_eq!(
            classify(CliKind::Pi, &message_only),
            Some(AgentErrorKind::QuotaExhausted)
        );
        let balance = rpc_error(Some(-32603), "insufficient balance, please top up", None);
        assert_eq!(
            classify(CliKind::Codebuddy, &balance),
            Some(AgentErrorKind::QuotaExhausted)
        );
    }

    #[test]
    fn protocol_auth_error_is_classified_before_vendor_rules() {
        let err = rpc_error(Some(-32000), "Authentication required", None);
        assert_eq!(
            classify(CliKind::Pi, &err),
            Some(AgentErrorKind::AuthRequired)
        );
    }

    #[test]
    fn every_cli_has_an_adapter_entry() {
        for cli in [CliKind::Pi, CliKind::Codebuddy, CliKind::Opencode] {
            assert!(
                ADAPTERS.iter().any(|adapter| adapter.cli == cli),
                "{} 缺少错误适配规则，新增 CLI 时请补进 ADAPTERS",
                cli.as_str()
            );
        }
    }

    #[test]
    fn ordinary_failure_is_not_classified() {
        let err = rpc_error(
            Some(-32603),
            "tool execution failed: file not found",
            Some(json!({"code": 500})),
        );
        assert_eq!(classify(CliKind::Codebuddy, &err), None);
        assert_eq!(
            classify(
                CliKind::Codebuddy,
                &rpc_error(None, "max_tokens exceeded", None)
            ),
            None
        );
    }
}
