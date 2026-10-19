//! Engine error types

use thiserror::Error;

#[derive(Debug, Error)]
pub enum EngineError {
    #[error("project not found: {0}")]
    NotFound(String),

    /// Caller-supplied id collides with an existing project on insert
    /// (HTTP layer maps this to 409, vs. 404 for NotFound)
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
    /// Machine-readable error code (closed set): the GUI command layer maps it
    /// to localized copy on the frontend; the English Display string serves
    /// logs and HTTP/MCP (the Agent-facing channel) and is independent of UI
    /// language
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

    /// Technical detail stripped of semantics (id / raw error text), for the
    /// frontend to interpolate as `{detail}`
    pub fn detail(&self) -> String {
        match self {
            Self::NotFound(id) | Self::IdExists(id) => id.clone(),
            Self::Spawn(m) => m.clone(),
            other => other.to_string(),
        }
    }
}

pub type EngineResult<T> = Result<T, EngineError>;
