//! noterm-engine: the process-management core library for NoTerm.
//!
//! Pure Rust with no Tauri dependency. Both the Phase 2 `noterm-mcp`
//! (stdio binary) and `noterm-app` (GUI) reuse this crate, so no change here
//! may introduce a Tauri dependency.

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

/// Engine version, taken from package.version
pub const ENGINE_VERSION: &str = env!("CARGO_PKG_VERSION");

/// Engine self-check message, reported by GUI / MCP at startup to confirm
/// the engine layer is ready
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
