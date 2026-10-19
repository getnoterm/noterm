//! noterm-engine：NoTerm 的进程管理核心库。
//!
//! 纯 Rust 实现，不依赖 Tauri。Phase 2 的 `noterm-mcp`（stdio 二进制）
//! 与 `noterm-app`（GUI）共同复用本 crate，因此任何改动都不得引入 Tauri 依赖。

pub mod cli;
pub mod engine;
pub mod error;
pub mod logfile;
pub mod manifest;
pub mod metrics;
pub mod proxy;
pub mod ring;
pub mod service;
pub mod shellenv;
pub mod stacks;
pub mod types;
pub mod url_detect;

pub use cli::{
    AgentConfidence, Attribution, AttributionKind, CliEntry, CliEvent, CliKind, CliRegistryMeta,
    CliSnapshot, CliSource, CliStatus, CliTool, CliUserEntry, CliUserPatch, GitHostKind,
    ManualAttribution, ProjectLocalTools, VersionPoint, VersionSource, parse_repo_url,
};
pub use engine::{CliRunError, Engine};
pub use error::{EngineError, EngineResult};
pub use logfile::LogPersistor;
pub use manifest::DetectedCommand;
pub use metrics::{Actor, AuditEvent, LiveDetail, MetricsSample, ProbeRecord, ProcRow};
pub use proxy::{NetworkConfig, ProxyMode, ProxySource, ResolvedProxy};
pub use ring::RingBuffer;
pub use service::DEFAULT_STOP_GRACE_MS;
pub use stacks::StackInfo;
pub use types::{
    ConfigEvent, LogEvent, LogLine, LogStream, PersistedStore, ProjectConfig, ResourceStats,
    RestartPolicy, RuntimeHint, ServiceEvent, ServiceSnapshot, ServiceState, ServiceStatus, new_id,
    now_ms, random_bytes_or_time,
};

/// 引擎版本，取自 package.version
pub const ENGINE_VERSION: &str = env!("CARGO_PKG_VERSION");

/// 引擎自检信息，GUI / MCP 启动时上报，确认引擎层就绪
pub fn engine_info() -> String {
    format!("noterm-engine v{ENGINE_VERSION} ready")
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn engine_info_contains_version() {
        assert!(engine_info().starts_with("noterm-engine v"));
    }
}
