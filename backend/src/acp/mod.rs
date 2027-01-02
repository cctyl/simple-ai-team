//! ACP（Agent Client Protocol）客户端运行时。
//!
//! - `client`：常驻 agent 子进程 + NDJSON JSON-RPC 2.0 传输
//! - `session`：每 (任务, 角色) 的会话 actor、队列、transcript、SSE 事件
//! - `errors`：按协议码 + 各 Agent 适配规则识别常见错误（额度耗尽、认证失败）
//! - `dialect`：各 Agent 对 ACP 的非标准扩展与差异（命令过滤、工具调用结构、权限模式、思考等级）

pub mod client;
pub mod dialect;
pub mod errors;
pub mod session;

pub use session::{
    AcpModelOption, SendTurnRequest, SessionManager, SessionSnapshot, probe_acp_agent,
    probe_acp_models, read_usage,
};
