//! 引擎错误类型

use thiserror::Error;

#[derive(Debug, Error)]
pub enum EngineError {
    #[error("project not found: {0}")]
    NotFound(String),

    /// 调用方自带 id 新增时撞上已有项目（HTTP 层映射 409，区别于 NotFound 的 404）
    #[error("project id already exists: {0}")]
    IdExists(String),

    #[error("service is already running")]
    AlreadyRunning,

    #[error("service is not running")]
    NotRunning,

    #[error("service is starting, please wait")]
    Starting,

    #[error("failed to start: {0}")]
    Spawn(String),

    #[error("IO error: {0}")]
    Io(#[from] std::io::Error),

    #[error("config parse error: {0}")]
    Json(#[from] serde_json::Error),
}

impl EngineError {
    /// 机器错误码（封闭集合）：GUI 命令层据此让前端本地化文案；Display
    /// 英文串供日志与 HTTP/MCP（Agent 口径）使用，不受界面语言影响
    pub fn code(&self) -> &'static str {
        match self {
            Self::NotFound(_) => "project_not_found",
            Self::IdExists(_) => "project_exists",
            Self::AlreadyRunning => "already_running",
            Self::NotRunning => "not_running",
            Self::Starting => "starting",
            Self::Spawn(_) => "spawn_failed",
            Self::Io(_) => "io_error",
            Self::Json(_) => "config_error",
        }
    }

    /// 去语义的技术细节（id / 错误原文），供前端 `{detail}` 插值
    pub fn detail(&self) -> String {
        match self {
            Self::NotFound(id) | Self::IdExists(id) => id.clone(),
            Self::Spawn(m) => m.clone(),
            other => other.to_string(),
        }
    }
}

pub type EngineResult<T> = Result<T, EngineError>;
