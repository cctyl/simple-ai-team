//! ACP（Agent Client Protocol）客户端运行时。
//!
//! - `client`：常驻 agent 子进程 + NDJSON JSON-RPC 2.0 传输
//! - `session`：每 (任务, 角色) 的会话 actor、队列、transcript、SSE 事件

pub mod client;
pub mod session;

pub use session::{
    AcpModelOption, SendTurnRequest, SessionManager, SessionSnapshot, probe_acp_agent,
    probe_acp_models, read_usage,
};
